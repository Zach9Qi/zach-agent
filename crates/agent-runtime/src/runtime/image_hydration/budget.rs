//! 整请求出站图片总字节预算控制：固定两档离散二次压小与最旧优先淘汰（T-134 / ADR-0030）。

use std::collections::HashMap;

use agent_core::CoreError;

use super::super::image_cache::{EncodeProfileKey, OutboundImageCacheKey};
use super::super::image_prepare::PreparedOutboundImage;
use super::{
    CachedAttachment, ImageHydrationHook, ImageSlot, RawImageData, SlotState,
    prepare_image_off_executor,
};

enum SecondaryCompressOutcome {
    Smaller(PreparedOutboundImage),
    Unchanged,
    Unavailable,
    Failed(String),
}

impl ImageHydrationHook {
    async fn compress_slot_for_profile(
        &self,
        slot: &mut ImageSlot,
        profile: EncodeProfileKey,
        raw_memo: &mut HashMap<String, CachedAttachment>,
    ) -> Result<SecondaryCompressOutcome, CoreError> {
        let (old_len, sha256_opt, raw_opt) = match &slot.state {
            SlotState::Ready {
                prepared,
                sha256,
                raw,
            } => (prepared.base64_data.len(), sha256.clone(), raw.clone()),
            _ => return Ok(SecondaryCompressOutcome::Unchanged),
        };

        let cached = sha256_opt.as_ref().and_then(|hash| {
            self.outbound_cache.get(&OutboundImageCacheKey {
                blob_sha256: hash.clone(),
                profile,
            })
        });
        let candidate = if let Some(hit) = cached {
            Some((*hit).clone())
        } else {
            let raw_data: RawImageData = match raw_opt {
                Some(raw_data) => raw_data,
                None => match self.lazy_load_slot_raw(&slot.source, raw_memo).await? {
                    CachedAttachment::Active(raw_data) => raw_data,
                    CachedAttachment::Unavailable => {
                        return Ok(SecondaryCompressOutcome::Unavailable);
                    }
                    CachedAttachment::Invalid(reason) => {
                        return Ok(SecondaryCompressOutcome::Failed(reason));
                    }
                },
            };
            let prepared_res = prepare_image_off_executor(&raw_data, profile).await;
            if let SlotState::Ready { raw, .. } = &mut slot.state {
                *raw = Some(raw_data);
            }
            match prepared_res {
                Ok(prepared) => {
                    if let Some(ref hash) = sha256_opt {
                        self.outbound_cache.insert(
                            OutboundImageCacheKey {
                                blob_sha256: hash.clone(),
                                profile,
                            },
                            prepared.clone(),
                        );
                    }
                    Some(prepared)
                }
                Err(_) => None,
            }
        };

        match candidate {
            Some(smaller) if smaller.base64_data.len() < old_len => {
                Ok(SecondaryCompressOutcome::Smaller(smaller))
            }
            _ => Ok(SecondaryCompressOutcome::Unchanged),
        }
    }

    pub(super) async fn enforce_total_byte_budget(
        &self,
        slots: &mut [ImageSlot],
        raw_memo: &mut HashMap<String, CachedAttachment>,
    ) -> Result<(), CoreError> {
        let limit = self.budget.max_total_base64_bytes;
        let mut total_b64: usize = slots
            .iter()
            .map(|s| s.state.base64_bytes())
            .fold(0usize, usize::saturating_add);
        if total_b64 <= limit {
            return Ok(());
        }

        // 阶段 1：对较早历史用户图（priority == 0）按最旧优先逐档降入固定离散档位（独立于动态超额/张数）。
        for profile in self.budget.secondary_profiles() {
            if total_b64 <= limit {
                break;
            }
            for slot in slots.iter_mut() {
                if total_b64 <= limit {
                    break;
                }
                if slot.priority != 0 {
                    continue;
                }
                let old_len = slot.state.base64_bytes();
                match self
                    .compress_slot_for_profile(slot, profile, raw_memo)
                    .await?
                {
                    SecondaryCompressOutcome::Smaller(smaller) => {
                        let saved = old_len.saturating_sub(smaller.base64_data.len());
                        total_b64 = total_b64.saturating_sub(saved);
                        if let SlotState::Ready { prepared, .. } = &mut slot.state {
                            *prepared = smaller;
                        }
                    }
                    SecondaryCompressOutcome::Unavailable => {
                        slot.state = SlotState::Unavailable(None);
                        total_b64 = total_b64.saturating_sub(old_len);
                    }
                    SecondaryCompressOutcome::Failed(reason) => {
                        slot.state = SlotState::Failed(reason);
                        total_b64 = total_b64.saturating_sub(old_len);
                    }
                    SecondaryCompressOutcome::Unchanged => {}
                }
            }
        }

        if total_b64 <= limit {
            return Ok(());
        }

        // 阶段 2：仍超限时按 (priority ASC, order ASC) 淘汰最旧图片。
        let mut eviction_order: Vec<usize> = slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state.is_live_image())
            .map(|(idx, _)| idx)
            .collect();
        eviction_order.sort_by_key(|&idx| (slots[idx].priority, slots[idx].order));

        for idx in eviction_order {
            if total_b64 <= limit {
                break;
            }
            let removed = slots[idx].state.base64_bytes();
            slots[idx].state = SlotState::OmitBudgetExceeded;
            total_b64 = total_b64.saturating_sub(removed);
        }
        Ok(())
    }
}
