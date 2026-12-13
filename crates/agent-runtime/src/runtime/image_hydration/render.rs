//! 水化后消息槽位回填、非视觉降级渲染与占位文案格式化（见 ADR-0030）。

use agent_core::{ContentBlock, ImageSource, ModelRequest, Role, ToolImageRef, ToolResultContent};

use super::{ImageSlot, SlotSource, SlotState};

const ANIMATED_GIF_NOTICE: &str = "[animated GIF: first frame extracted]";

pub(super) fn tool_image_label(img_ref: &ToolImageRef) -> &str {
    match img_ref {
        ToolImageRef::LocalFile { display_path, .. } => display_path.as_str(),
        ToolImageRef::Attachment { source_label, .. } => {
            source_label.as_deref().unwrap_or("attachment")
        }
    }
}

pub(super) fn downgrade_non_vision_request(request: &mut ModelRequest) {
    for msg in &mut request.messages {
        match msg.role {
            Role::User => {
                let original = std::mem::take(&mut msg.content);
                let mut out = Vec::with_capacity(original.len());
                for block in original {
                    match block {
                        ContentBlock::Image { .. } => out.push(ContentBlock::Text {
                            text: "[image | omitted: active model does not support vision]"
                                .to_owned(),
                        }),
                        ContentBlock::ImageRef {
                            seq_no, filename, ..
                        } => out.push(ContentBlock::Text {
                            text: format!(
                                "[Image #{seq_no} | filename: {filename} | omitted: active model does not support vision]"
                            ),
                        }),
                        other => out.push(other),
                    }
                }
                msg.content = out;
            }
            Role::Tool => {
                for block in &mut msg.content {
                    let ContentBlock::ToolResult { content, .. } = block else {
                        continue;
                    };
                    let original = std::mem::take(content);
                    let mut out = Vec::with_capacity(original.len());
                    for item in original {
                        match item {
                            ToolResultContent::ImageRef(img_ref) => {
                                out.push(ToolResultContent::Text(format!(
                                    "[image {} | omitted: active model does not support vision]",
                                    tool_image_label(&img_ref)
                                )));
                            }
                            ToolResultContent::Image(_) => {
                                out.push(ToolResultContent::Text(
                                    "[image | omitted: active model does not support vision]"
                                        .to_owned(),
                                ));
                            }
                            other => out.push(other),
                        }
                    }
                    *content = out;
                }
            }
            Role::Assistant => {}
        }
    }
}

pub(super) fn apply_slots(request: &mut ModelRequest, slots: Vec<ImageSlot>) {
    let mut slot_iter = slots.into_iter();
    for msg in &mut request.messages {
        match msg.role {
            Role::User => {
                let original = std::mem::take(&mut msg.content);
                let mut hydrated = Vec::with_capacity(original.len().saturating_mul(2));
                for block in original {
                    match block {
                        ContentBlock::ImageRef { .. } | ContentBlock::Image { .. } => {
                            let slot = slot_iter
                                .next()
                                .expect("slot count matches request image blocks");
                            render_user_slot(slot, &mut hydrated);
                        }
                        other => hydrated.push(other),
                    }
                }
                msg.content = hydrated;
            }
            Role::Tool => {
                for block in &mut msg.content {
                    let ContentBlock::ToolResult { content, .. } = block else {
                        continue;
                    };
                    let original = std::mem::take(content);
                    let mut hydrated = Vec::with_capacity(original.len());
                    for item in original {
                        match item {
                            ToolResultContent::ImageRef(_) | ToolResultContent::Image(_) => {
                                let slot = slot_iter
                                    .next()
                                    .expect("slot count matches tool image items");
                                render_tool_slot(slot, &mut hydrated);
                            }
                            other => hydrated.push(other),
                        }
                    }
                    *content = hydrated;
                }
            }
            Role::Assistant => {}
        }
    }
}

fn render_user_slot(slot: ImageSlot, out: &mut Vec<ContentBlock>) {
    match slot.source {
        SlotSource::UserAttachment {
            seq_no,
            filename,
            reattached,
            ..
        } => match slot.state {
            SlotState::Ready { prepared, .. } => {
                let anchor = if reattached {
                    format!("[Re-attached Image #{seq_no} | filename: {filename}]")
                } else {
                    format!("[Image #{seq_no} | filename: {filename}]")
                };
                out.push(ContentBlock::Text { text: anchor });
                if prepared.animated_gif_extracted {
                    out.push(ContentBlock::Text {
                        text: ANIMATED_GIF_NOTICE.to_owned(),
                    });
                }
                out.push(ContentBlock::Image {
                    source: ImageSource::Base64 {
                        media_type: prepared.media_type,
                        data: prepared.base64_data,
                    },
                });
            }
            SlotState::OmitBudgetExceeded => out.push(ContentBlock::Text {
                text: format!(
                    "[Image #{seq_no} | filename: {filename} | omitted: request image budget exceeded (use #{seq_no} to re-attach if needed)]"
                ),
            }),
            SlotState::Unavailable(_) => out.push(ContentBlock::Text {
                text: format!(
                    "[Image #{seq_no} | filename: {filename} | local image cleaned up or missing]"
                ),
            }),
            SlotState::Failed(reason) => out.push(ContentBlock::Text {
                text: format!(
                    "[Image #{seq_no} | filename: {filename} | omitted: image preparation failed ({reason})]"
                ),
            }),
            SlotState::Passthrough(source) => out.push(ContentBlock::Image { source }),
            SlotState::Pending => {}
        },
        SlotSource::UserRawImage(_) => match slot.state {
            SlotState::Ready { prepared, .. } => {
                if prepared.animated_gif_extracted {
                    out.push(ContentBlock::Text {
                        text: ANIMATED_GIF_NOTICE.to_owned(),
                    });
                }
                out.push(ContentBlock::Image {
                    source: ImageSource::Base64 {
                        media_type: prepared.media_type,
                        data: prepared.base64_data,
                    },
                });
            }
            SlotState::Passthrough(source) => out.push(ContentBlock::Image { source }),
            SlotState::OmitBudgetExceeded => out.push(ContentBlock::Text {
                text: "[image | omitted: request image budget exceeded]".to_owned(),
            }),
            SlotState::Unavailable(_) => out.push(ContentBlock::Text {
                text: "[image | local image cleaned up or missing]".to_owned(),
            }),
            SlotState::Failed(reason) => out.push(ContentBlock::Text {
                text: format!("[image | omitted: image preparation failed ({reason})]"),
            }),
            SlotState::Pending => {}
        },
        SlotSource::ToolRef { .. } | SlotSource::ToolRawImage(_) => {}
    }
}

fn render_tool_slot(slot: ImageSlot, out: &mut Vec<ToolResultContent>) {
    match slot.source {
        SlotSource::ToolRef { img_ref, .. } => {
            let label = tool_image_label(&img_ref);
            match slot.state {
                SlotState::Ready { prepared, .. } => {
                    if prepared.animated_gif_extracted {
                        out.push(ToolResultContent::Text(ANIMATED_GIF_NOTICE.to_owned()));
                    }
                    out.push(ToolResultContent::Image(ImageSource::Base64 {
                        media_type: prepared.media_type,
                        data: prepared.base64_data,
                    }));
                }
                SlotState::OmitBudgetExceeded => out.push(ToolResultContent::Text(format!(
                    "[image {label} | omitted: request image budget exceeded]"
                ))),
                SlotState::Unavailable(Some(reason)) => out.push(ToolResultContent::Text(format!(
                    "[image {label} | local image cleaned up or missing ({reason})]"
                ))),
                SlotState::Unavailable(None) => out.push(ToolResultContent::Text(format!(
                    "[image {label} | local image cleaned up or missing]"
                ))),
                SlotState::Failed(reason) => out.push(ToolResultContent::Text(format!(
                    "[image {label} | omitted: image preparation failed ({reason})]"
                ))),
                SlotState::Passthrough(source) => out.push(ToolResultContent::Image(source)),
                SlotState::Pending => {}
            }
        }
        SlotSource::ToolRawImage(_) => match slot.state {
            SlotState::Ready { prepared, .. } => {
                if prepared.animated_gif_extracted {
                    out.push(ToolResultContent::Text(ANIMATED_GIF_NOTICE.to_owned()));
                }
                out.push(ToolResultContent::Image(ImageSource::Base64 {
                    media_type: prepared.media_type,
                    data: prepared.base64_data,
                }));
            }
            SlotState::Passthrough(source) => out.push(ToolResultContent::Image(source)),
            SlotState::OmitBudgetExceeded => out.push(ToolResultContent::Text(
                "[image | omitted: request image budget exceeded]".to_owned(),
            )),
            SlotState::Unavailable(_) => out.push(ToolResultContent::Text(
                "[image | local image cleaned up or missing]".to_owned(),
            )),
            SlotState::Failed(reason) => out.push(ToolResultContent::Text(format!(
                "[image | omitted: image preparation failed ({reason})]"
            ))),
            SlotState::Pending => {}
        },
        SlotSource::UserAttachment { .. } | SlotSource::UserRawImage(_) => {}
    }
}
