// 对话内嵌只读终端的轻量命令行词法高亮器：
// - 兼顾 PowerShell（PSReadLine 视觉惯例）与 POSIX shell，仅输出 7 类语义 Token，
//   样式类直接映射 src/styles.css 中的 --terminal-ansi-* 变量（亮/暗对比度均 ≥ 4.5:1）；
// - 严格保真不变量：所有 token.text 拼接结果恒等于原始 command 字符串。

export type CommandTokenKind =
  | "plain"
  | "cmdlet"
  | "var"
  | "flag"
  | "string"
  | "operator"
  | "comment";

export type CommandHighlightSyntax = "powerShell" | "posix";

export interface CommandToken {
  readonly kind: CommandTokenKind;
  readonly text: string;
}

const MAX_HIGHLIGHT_LENGTH = 4096;

function isWhitespace(ch: string): boolean {
  return ch === " " || ch === "\t" || ch === "\r" || ch === "\n";
}

function isAsciiLetter(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z");
}

function isAsciiDigit(ch: string): boolean {
  return ch >= "0" && ch <= "9";
}

function isVarChar(ch: string): boolean {
  return isAsciiLetter(ch) || isAsciiDigit(ch) || ch === "_" || ch === ":";
}

function isWordStop(ch: string): boolean {
  return (
    isWhitespace(ch) ||
    ch === "'" ||
    ch === '"' ||
    ch === "$" ||
    ch === "|" ||
    ch === ";" ||
    ch === "&" ||
    ch === ">" ||
    ch === "<" ||
    ch === "(" ||
    ch === ")" ||
    ch === "{" ||
    ch === "}" ||
    ch === "="
  );
}

function isIdentifier(word: string): boolean {
  if (word.length === 0) return false;
  const first = word[0] ?? "";
  if (!isAsciiLetter(first) && first !== "_") return false;
  for (let i = 1; i < word.length; i += 1) {
    const ch = word[i] ?? "";
    if (!isAsciiLetter(ch) && !isAsciiDigit(ch) && ch !== "_") return false;
  }
  return true;
}

function isCommandNameCandidate(word: string): boolean {
  if (word.length === 0) return false;
  const first = word[0] ?? "";
  // 排除类型字面量 [pscustomobject]、数字、路径前缀（./、/、\）及参数
  return isAsciiLetter(first) || first === "_";
}

function pushToken(target: CommandToken[], kind: CommandTokenKind, text: string): void {
  if (text.length === 0) return;
  const prev = target[target.length - 1];
  if (prev && prev.kind === kind) {
    target[target.length - 1] = { kind, text: prev.text + text };
  } else {
    target.push({ kind, text });
  }
}

function scanSingleQuoted(input: string, start: number): number {
  let i = start + 1;
  while (i < input.length) {
    if (input[i] === "'") {
      // PowerShell 单引号字符串用连续两个单引号转义自身
      if (input[i + 1] === "'") {
        i += 2;
        continue;
      }
      return i + 1;
    }
    i += 1;
  }
  return i;
}

function scanDoubleQuoted(input: string, start: number, syntax: CommandHighlightSyntax): number {
  let i = start + 1;
  while (i < input.length) {
    const ch = input[i];
    // PowerShell 双引号仅使用反引号转义（避免 `"C:\Users\demo\"` 误吞闭合引号）；POSIX 使用反斜杠转义。
    const isEscape = syntax === "powerShell" ? ch === "`" : ch === "\\";
    if (isEscape && i + 1 < input.length) {
      i += 2;
      continue;
    }
    if (ch === '"') return i + 1;
    i += 1;
  }
  return i;
}

function scanVariable(input: string, start: number): number {
  const next = input[start + 1];
  if (next === undefined) return start + 1;
  if (next === "{") {
    const close = input.indexOf("}", start + 2);
    return close === -1 ? input.length : close + 1;
  }
  if (next === "?" || next === "$" || next === "!" || next === "@" || next === "*") {
    return start + 2;
  }
  if (next === "_" && !isVarChar(input[start + 2] ?? "")) {
    return start + 2;
  }
  if (isAsciiDigit(next)) {
    let i = start + 2;
    while (i < input.length && isAsciiDigit(input[i] ?? "")) i += 1;
    return i;
  }
  if (isAsciiLetter(next) || next === "_") {
    let i = start + 2;
    while (i < input.length && isVarChar(input[i] ?? "")) i += 1;
    return i;
  }
  return start + 1;
}

function matchRedirectOperator(input: string, start: number): number {
  // 匹配 2>&1、1>&2、&>、2>>、1>> 等常见重定向组合
  const rest = input.slice(start, start + 4);
  if (/^[0-2]>&[0-2]/.test(rest)) return start + 4;
  if (/^[0-2]>>/.test(rest)) return start + 3;
  if (/^[0-2]>/.test(rest) && !isAsciiDigit(input[start - 1] ?? "")) return start + 2;
  return -1;
}

/** 将 shell / PowerShell 命令行拆分为轻量语义高亮片段。 */
export function tokenizeShellCommand(
  command: string,
  syntax: CommandHighlightSyntax = "posix",
): CommandToken[] {
  if (command.length === 0) return [];
  if (command.length > MAX_HIGHLIGHT_LENGTH) {
    return [{ kind: "plain", text: command }];
  }

  const tokens: CommandToken[] = [];
  let i = 0;
  let expectCommand = true;
  let prevWasVar = false;
  let atBoundary = true;

  while (i < command.length) {
    const ch = command[i] ?? "";

    // 1. 空白字符
    if (isWhitespace(ch)) {
      let end = i + 1;
      let sawNewline = ch === "\n";
      while (end < command.length && isWhitespace(command[end] ?? "")) {
        if (command[end] === "\n") sawNewline = true;
        end += 1;
      }
      pushToken(tokens, "plain", command.slice(i, end));
      if (sawNewline) {
        expectCommand = true;
        prevWasVar = false;
      }
      atBoundary = true;
      i = end;
      continue;
    }

    // 2. 行尾注释（仅词边界起始）
    if (ch === "#" && atBoundary) {
      const nl = command.indexOf("\n", i);
      const end = nl === -1 ? command.length : nl;
      pushToken(tokens, "comment", command.slice(i, end));
      expectCommand = false;
      prevWasVar = false;
      atBoundary = false;
      i = end;
      continue;
    }

    // 3. 引号字符串
    if (ch === "'") {
      const end = scanSingleQuoted(command, i);
      pushToken(tokens, "string", command.slice(i, end));
      expectCommand = false;
      prevWasVar = false;
      atBoundary = false;
      i = end;
      continue;
    }
    if (ch === '"') {
      const end = scanDoubleQuoted(command, i, syntax);
      pushToken(tokens, "string", command.slice(i, end));
      expectCommand = false;
      prevWasVar = false;
      atBoundary = false;
      i = end;
      continue;
    }

    // 4. 子表达式 $( 与变量 $var
    if (ch === "$") {
      if (command[i + 1] === "(") {
        pushToken(tokens, "plain", "$(");
        expectCommand = true;
        prevWasVar = false;
        atBoundary = true;
        i += 2;
        continue;
      }
      const end = scanVariable(command, i);
      if (end > i + 1) {
        pushToken(tokens, "var", command.slice(i, end));
        expectCommand = false;
        prevWasVar = true;
      } else {
        pushToken(tokens, "plain", "$");
        expectCommand = false;
        prevWasVar = false;
      }
      atBoundary = false;
      i = end;
      continue;
    }

    // 5. 文件描述符重定向（如 2>&1）
    if (atBoundary && (ch === "1" || ch === "2" || ch === "0")) {
      const redirEnd = matchRedirectOperator(command, i);
      if (redirEnd !== -1) {
        pushToken(tokens, "operator", command.slice(i, redirEnd));
        expectCommand = false;
        prevWasVar = false;
        atBoundary = false;
        i = redirEnd;
        continue;
      }
    }

    // 6. 管道、分号、逻辑与或、赋值与重定向运算符
    if (ch === "|" || ch === "&") {
      const two = command[i + 1] === ch;
      const end = i + (two ? 2 : 1);
      pushToken(tokens, "operator", command.slice(i, end));
      expectCommand = ch === "|" || two;
      prevWasVar = false;
      atBoundary = true;
      i = end;
      continue;
    }
    if (ch === ";") {
      pushToken(tokens, "operator", ";");
      expectCommand = true;
      prevWasVar = false;
      atBoundary = true;
      i += 1;
      continue;
    }
    if (ch === "=") {
      pushToken(tokens, "operator", "=");
      // PowerShell 赋值 `$files = Get-ChildItem ...` 后紧跟的往往是 cmdlet/命令
      expectCommand = prevWasVar;
      prevWasVar = false;
      atBoundary = true;
      i += 1;
      continue;
    }
    if (ch === ">" || ch === "<") {
      const two = command[i + 1] === ch;
      const end = i + (two ? 2 : 1);
      pushToken(tokens, "operator", command.slice(i, end));
      expectCommand = false;
      prevWasVar = false;
      atBoundary = true;
      i = end;
      continue;
    }

    // 7. 分组括号
    if (ch === "(" || ch === "{") {
      pushToken(tokens, "plain", ch);
      expectCommand = true;
      prevWasVar = false;
      atBoundary = true;
      i += 1;
      continue;
    }
    if (ch === ")" || ch === "}") {
      pushToken(tokens, "plain", ch);
      expectCommand = false;
      prevWasVar = false;
      atBoundary = false;
      i += 1;
      continue;
    }

    // 8. 命令行选项（-Recurse / -notmatch / --workspace / -p）
    if (ch === "-" && atBoundary) {
      const next = command[i + 1] ?? "";
      const afterTwo = command[i + 2] ?? "";
      const isFlag =
        isAsciiLetter(next) || (next === "-" && isAsciiLetter(afterTwo));
      if (isFlag) {
        let end = i + 1;
        while (end < command.length && !isWordStop(command[end] ?? "")) {
          end += 1;
        }
        pushToken(tokens, "flag", command.slice(i, end));
        expectCommand = false;
        prevWasVar = false;
        atBoundary = false;
        i = end;
        continue;
      }
    }

    // 9. 普通词（命令名或参数值）
    let end = i + 1;
    while (end < command.length && !isWordStop(command[end] ?? "")) {
      end += 1;
    }
    const word = command.slice(i, end);
    const followedByAssign = command[end] === "=" && isIdentifier(word);
    if (followedByAssign) {
      // 如 `FOO=1 cargo test` 或 PowerShell 哈希表 `@{ f=... }`：键名本身不当命令高亮
      pushToken(tokens, "plain", word);
      prevWasVar = false;
      // 保留 expectCommand（但等号处理后会置 false，避免 `f=Get...` 误判）
      expectCommand = false;
    } else if (expectCommand && isCommandNameCandidate(word)) {
      pushToken(tokens, "cmdlet", word);
      expectCommand = false;
      prevWasVar = false;
    } else {
      pushToken(tokens, "plain", word);
      expectCommand = false;
      prevWasVar = false;
    }
    atBoundary = false;
    i = end;
  }

  return tokens;
}
