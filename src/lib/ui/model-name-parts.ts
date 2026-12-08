export interface ModelNameParts {
  namespace: string;
  primary: string;
  suffix: string;
}

// 拆解模型标识的层级片段（如 `anthropic/claude-3-5-sonnet-20241022` 或 `deepseek/deepseek-r1:free`），
// 保持拼接后的原始文本逐字不变，仅在视觉上弱化命名空间与版本日期/渠道后缀以突出模型主体名。
export function splitModelNameParts(model: string): ModelNameParts {
  const slashIndex = model.lastIndexOf("/");
  const hasNamespace = slashIndex > 0 && slashIndex < model.length - 1;
  const namespace = hasNamespace ? model.slice(0, slashIndex + 1) : "";
  const rest = hasNamespace ? model.slice(slashIndex + 1) : model;

  const dateMatch = /^(.+?)(-\d{8})$/.exec(rest);
  if (dateMatch?.[1] && dateMatch[2]) {
    return { namespace, primary: dateMatch[1], suffix: dateMatch[2] };
  }

  const tagMatch = /^(.+?)(:[a-zA-Z0-9._-]+)$/.exec(rest);
  if (tagMatch?.[1] && tagMatch[2]) {
    return { namespace, primary: tagMatch[1], suffix: tagMatch[2] };
  }

  return { namespace, primary: rest, suffix: "" };
}
