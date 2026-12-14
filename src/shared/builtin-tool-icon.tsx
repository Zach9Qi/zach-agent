import Wrench from "~icons/lucide/wrench";

import { BUILTIN_TOOL_ICONS } from "./builtin-tool-icons";
import { isBuiltinToolName } from "./builtin-tools";

export interface BuiltinToolIconProps {
  toolName: string;
  size?: number;
  strokeWidth?: number;
  className?: string;
}

export function BuiltinToolIcon({
  toolName,
  size = 16,
  strokeWidth = 1.6,
  className,
}: BuiltinToolIconProps) {
  const Icon = isBuiltinToolName(toolName) ? BUILTIN_TOOL_ICONS[toolName] : Wrench;
  return <Icon size={size} strokeWidth={strokeWidth} aria-hidden className={className} />;
}
