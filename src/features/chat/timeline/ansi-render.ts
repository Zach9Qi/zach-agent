// 对话内嵌只读终端的轻量安全 ANSI SGR 解析器（T-094 / ADR-0026 第 5 节）：
// - 仅解析安全 SGR 样式（16 色 / 256 色 / 24 位真彩、粗体/暗淡/斜体/下划线/反显），标准 16 色直接映射
//   --terminal-ansi-0..15 语义色板，随亮暗主题自动热同步；
// - 正确折叠运行期 \r 原地进度刷新，并剥离任何非 SGR 控制转义序列（零 innerHTML 注入面）。

declare module "react" {
  interface CSSProperties {
    "--inline-ansi-fg"?: string | undefined;
    "--inline-ansi-bg"?: string | undefined;
  }
}

export interface AnsiSegment {
  readonly text: string;
  readonly fg?: string;
  readonly bg?: string;
  readonly bold?: boolean;
  readonly dim?: boolean;
  readonly italic?: boolean;
  readonly underline?: boolean;
}

interface SgrState {
  fg?: string | undefined;
  bg?: string | undefined;
  bold: boolean;
  dim: boolean;
  italic: boolean;
  underline: boolean;
  inverse: boolean;
}

const CUBE_LEVELS = [0, 95, 135, 175, 215, 255] as const;

function clampByte(n: number): number {
  if (!Number.isFinite(n)) return 0;
  return Math.max(0, Math.min(255, Math.trunc(n)));
}

function ansi16Var(index: number): string {
  return `var(--terminal-ansi-${index})`;
}

function ansi256ToCss(index: number): string | undefined {
  if (!Number.isFinite(index) || index < 0 || index > 255) return undefined;
  const idx = Math.trunc(index);
  if (idx < 16) return ansi16Var(idx);
  if (idx < 232) {
    const offset = idx - 16;
    const r = CUBE_LEVELS[Math.floor(offset / 36)] ?? 0;
    const g = CUBE_LEVELS[Math.floor((offset % 36) / 6)] ?? 0;
    const b = CUBE_LEVELS[offset % 6] ?? 0;
    return `rgb(${r} ${g} ${b})`;
  }
  const gray = 8 + (idx - 232) * 10;
  return `rgb(${gray} ${gray} ${gray})`;
}

function resetState(state: SgrState): void {
  state.fg = undefined;
  state.bg = undefined;
  state.bold = false;
  state.dim = false;
  state.italic = false;
  state.underline = false;
  state.inverse = false;
}

function applyExtendedColor(
  state: SgrState,
  isBg: boolean,
  mode: number,
  a: number | undefined,
  b: number | undefined,
  c: number | undefined,
): number {
  if (mode === 5 && a !== undefined) {
    const color = ansi256ToCss(a);
    if (color !== undefined) {
      if (isBg) state.bg = color;
      else state.fg = color;
    }
    return 2;
  }
  if (mode === 2 && a !== undefined && b !== undefined && c !== undefined) {
    const color = `rgb(${clampByte(a)} ${clampByte(b)} ${clampByte(c)})`;
    if (isBg) state.bg = color;
    else state.fg = color;
    return 4;
  }
  return 0;
}

function parseIntOrZero(token: string): number {
  if (token.length === 0) return 0;
  const parsed = Number.parseInt(token, 10);
  return Number.isNaN(parsed) ? 0 : parsed;
}

function applySgrParams(state: SgrState, rawParams: string): void {
  if (rawParams.length === 0) {
    resetState(state);
    return;
  }
  const tokens = rawParams.split(";");
  for (let i = 0; i < tokens.length; i += 1) {
    const token = tokens[i] ?? "";
    if (token.includes(":")) {
      const sub = token.split(":").map(parseIntOrZero);
      const head = sub[0];
      if ((head === 38 || head === 48) && sub[1] === 5 && sub.length >= 3) {
        applyExtendedColor(state, head === 48, 5, sub[2], undefined, undefined);
      } else if ((head === 38 || head === 48) && sub[1] === 2) {
        // 兼容 ITU T.416 `38:2::r:g:b`（带颜色空间槽位）与简写 `38:2:r:g:b`。
        const offset = sub.length >= 6 ? 3 : 2;
        applyExtendedColor(state, head === 48, 2, sub[offset], sub[offset + 1], sub[offset + 2]);
      }
      continue;
    }

    const code = parseIntOrZero(token);
    if (code === 0) {
      resetState(state);
    } else if (code === 1) {
      state.bold = true;
    } else if (code === 2) {
      state.dim = true;
    } else if (code === 3) {
      state.italic = true;
    } else if (code === 4) {
      state.underline = true;
    } else if (code === 7) {
      state.inverse = true;
    } else if (code === 22) {
      state.bold = false;
      state.dim = false;
    } else if (code === 23) {
      state.italic = false;
    } else if (code === 24) {
      state.underline = false;
    } else if (code === 27) {
      state.inverse = false;
    } else if (code >= 30 && code <= 37) {
      state.fg = ansi16Var(code - 30);
    } else if (code === 39) {
      state.fg = undefined;
    } else if (code >= 40 && code <= 47) {
      state.bg = ansi16Var(code - 40);
    } else if (code === 49) {
      state.bg = undefined;
    } else if (code >= 90 && code <= 97) {
      state.fg = ansi16Var(code - 90 + 8);
    } else if (code >= 100 && code <= 107) {
      state.bg = ansi16Var(code - 100 + 8);
    } else if (code === 38 || code === 48) {
      const mode = tokens[i + 1] !== undefined ? parseIntOrZero(tokens[i + 1] ?? "") : -1;
      const a = tokens[i + 2] !== undefined ? parseIntOrZero(tokens[i + 2] ?? "") : undefined;
      const b = tokens[i + 3] !== undefined ? parseIntOrZero(tokens[i + 3] ?? "") : undefined;
      const c = tokens[i + 4] !== undefined ? parseIntOrZero(tokens[i + 4] ?? "") : undefined;
      i += applyExtendedColor(state, code === 48, mode, a, b, c);
    }
  }
}

function matchSgrEnd(input: string, start: number): number {
  if (input.charCodeAt(start) !== 0x1b || input.charCodeAt(start + 1) !== 0x5b) {
    return -1;
  }
  let i = start + 2;
  while (i < input.length) {
    const ch = input.charCodeAt(i);
    if (ch === 0x6d) return i + 1; // 'm'
    if ((ch >= 0x30 && ch <= 0x39) || ch === 0x3b || ch === 0x3a) {
      i += 1;
      continue;
    }
    return -1;
  }
  return -1;
}

function skipNonSgrEscape(input: string, start: number): number {
  if (start + 1 >= input.length) return start + 1;
  const next = input.charCodeAt(start + 1);
  if (next === 0x5b) {
    // CSI: 参数/中间字节 0x20..=0x3F，单终结字节 0x40..=0x7E，遇换行或非法字符立即停止。
    let i = start + 2;
    while (i < input.length) {
      const ch = input.charCodeAt(i);
      if (ch >= 0x20 && ch <= 0x3f) i += 1;
      else break;
    }
    if (i < input.length) {
      const fin = input.charCodeAt(i);
      if (fin >= 0x40 && fin <= 0x7e) i += 1;
    }
    return i;
  }
  if (next === 0x5d || next === 0x50 || next === 0x5f || next === 0x5e || next === 0x58) {
    let i = start + 2;
    while (i < input.length) {
      const ch = input.charCodeAt(i);
      if (ch === 0x07) return i + 1;
      if (ch === 0x1b && input.charCodeAt(i + 1) === 0x5c) return i + 2;
      if (ch === 0x1b || ch === 0x0a || ch === 0x0d) return i;
      i += 1;
    }
    return i;
  }
  if (next >= 0x20 && next <= 0x2f) {
    let i = start + 2;
    while (i < input.length) {
      const ch = input.charCodeAt(i);
      if (ch >= 0x20 && ch <= 0x2f) i += 1;
      else break;
    }
    if (i < input.length) {
      const fin = input.charCodeAt(i);
      if (fin >= 0x30 && fin <= 0x7e) i += 1;
    }
    return i;
  }
  if (next >= 0x30 && next <= 0x7e) {
    return start + 2;
  }
  return start + 1;
}

function buildSegment(text: string, state: SgrState): AnsiSegment {
  const effectiveFg = state.inverse ? (state.bg ?? "var(--terminal-bg)") : state.fg;
  const effectiveBg = state.inverse ? (state.fg ?? "var(--terminal-fg)") : state.bg;
  return {
    text,
    ...(effectiveFg !== undefined ? { fg: effectiveFg } : {}),
    ...(effectiveBg !== undefined ? { bg: effectiveBg } : {}),
    ...(state.bold ? { bold: true } : {}),
    ...(state.dim ? { dim: true } : {}),
    ...(state.italic ? { italic: true } : {}),
    ...(state.underline ? { underline: true } : {}),
  };
}

function sameStyle(a: AnsiSegment, b: AnsiSegment): boolean {
  return (
    a.fg === b.fg &&
    a.bg === b.bg &&
    a.bold === b.bold &&
    a.dim === b.dim &&
    a.italic === b.italic &&
    a.underline === b.underline
  );
}

function pushMergedSegment(target: AnsiSegment[], next: AnsiSegment): void {
  if (next.text.length === 0) return;
  const prev = target[target.length - 1];
  if (prev && sameStyle(prev, next)) {
    target[target.length - 1] = { ...prev, text: prev.text + next.text };
  } else {
    target.push(next);
  }
}

/**
 * 将终端展示文本解析为安全样式片段数组：
 * - 单趟 SGR 状态机跨 `\r` 与 `\n` 保持样式连续，避免 `\x1b[32m20%\r100%\x1b[0m` 丢失前景色；
 * - 遇到裸 `\r` 仅标记待覆盖，只有后续真实可见文本到达时才清空当前行旧帧，
 *   确保 `\x1b[32mBuilding...\r\x1b[0m\ndone` 这类纯 SGR 尾帧仅更新状态而不抹除正文；
 * - 合并相邻同样式片段以最小化 DOM 节点数。
 */
export function parseAnsiSegments(input: string): AnsiSegment[] {
  if (input.length === 0) return [];
  const normalized = input.includes("\r\n") ? input.replaceAll("\r\n", "\n") : input;
  if (!normalized.includes("\x1b") && !normalized.includes("\r")) {
    return [{ text: normalized }];
  }

  const state: SgrState = {
    bold: false,
    dim: false,
    italic: false,
    underline: false,
    inverse: false,
  };
  const output: AnsiSegment[] = [];
  const lines = normalized.split("\n");

  for (let lineIndex = 0; lineIndex < lines.length; lineIndex += 1) {
    const line = lines[lineIndex] ?? "";
    let lineSegs: AnsiSegment[] = [];
    let pendingCarriageReturn = false;
    let cursor = 0;

    const pushLineText = (chunk: string) => {
      if (chunk.length === 0) return;
      if (pendingCarriageReturn) {
        lineSegs = [];
        pendingCarriageReturn = false;
      }
      pushMergedSegment(lineSegs, buildSegment(chunk, state));
    };

    while (cursor < line.length) {
      const ch = line.charCodeAt(cursor);
      if (ch === 0x0d) {
        pendingCarriageReturn = true;
        cursor += 1;
        continue;
      }
      if (ch === 0x1b) {
        const sgrEnd = matchSgrEnd(line, cursor);
        if (sgrEnd !== -1) {
          applySgrParams(state, line.slice(cursor + 2, sgrEnd - 1));
          cursor = sgrEnd;
        } else {
          cursor = skipNonSgrEscape(line, cursor);
        }
        continue;
      }
      let nextSpecial = cursor + 1;
      while (nextSpecial < line.length) {
        const code = line.charCodeAt(nextSpecial);
        if (code === 0x1b || code === 0x0d) break;
        nextSpecial += 1;
      }
      pushLineText(line.slice(cursor, nextSpecial));
      cursor = nextSpecial;
    }

    for (const seg of lineSegs) {
      pushMergedSegment(output, seg);
    }
    if (lineIndex < lines.length - 1) {
      pushMergedSegment(output, { text: "\n" });
    }
  }

  return output;
}
