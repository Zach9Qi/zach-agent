// @vitest-environment node
import { describe, expect, it } from "vitest";

import { tokenizeShellCommand } from "./command-highlight";

function joinTokens(command: string): string {
  return tokenizeShellCommand(command)
    .map((token) => token.text)
    .join("");
}

describe("tokenizeShellCommand", () => {
  it("空串返回空数组，任意复杂命令拼接后严格等于原输入", () => {
    expect(tokenizeShellCommand("")).toEqual([]);
    const samples = [
      "$files = Get-ChildItem -Recurse -File -Filter *.rs -Path crates,src-tauri | Where-Object { $_.FullName -notmatch '\\\\target\\\\' }; $files | ForEach-Object { [pscustomobject]@{ f=$_.FullName.Replace((Get-Location).Path+'\\',''); u=(Select-String -Path $_.FullName -Pattern '\\.unwrap\\(\\)|\\.expect\\(' | Measure-Object).Count } } | Sort-Object u -Descending | Select-Object -First 8 | Format-Table -AutoSize",
      'cargo test -p command-guard 2>&1 | Select-Object -Last 15 # 仅看尾部',
      "git status -sb && bun run \"test:e2e\" -- 'a''b'",
      "echo ${HOME} $env:PATH $? $$ $(pwd)",
      "cat a.txt > out.txt\npython harness/bin/hx.py check docs",
    ];
    for (const sample of samples) {
      expect(joinTokens(sample)).toBe(sample);
    }
  });

  it("PowerShell 管道命令按 PSReadLine 语义准确拆分变量、cmdlet、参数、字符串与运算符", () => {
    const cmd =
      "$files = Get-ChildItem -Recurse -Path crates | Where-Object { $_.FullName -notmatch '\\\\target\\\\' } | Format-Table -AutoSize";
    const tokens = tokenizeShellCommand(cmd);
    const byKind = (kind: string) => tokens.filter((t) => t.kind === kind).map((t) => t.text);

    expect(byKind("var")).toEqual(["$files", "$_"]);
    expect(byKind("cmdlet")).toEqual(["Get-ChildItem", "Where-Object", "Format-Table"]);
    expect(byKind("flag")).toEqual(["-Recurse", "-Path", "-notmatch", "-AutoSize"]);
    expect(byKind("string")).toEqual(["'\\\\target\\\\'"]);
    expect(byKind("operator")).toEqual(["=", "|", "|"]);
    expect(joinTokens(cmd)).toBe(cmd);
  });

  it("POSIX 链式命令与重定向准确识别命令名、选项、引号与注释，不误标键值对", () => {
    const cmd = 'cargo test --workspace 2>&1 && git log -n 5 # 检查提交';
    const tokens = tokenizeShellCommand(cmd);
    const byKind = (kind: string) => tokens.filter((t) => t.kind === kind).map((t) => t.text);

    expect(byKind("cmdlet")).toEqual(["cargo", "git"]);
    expect(byKind("flag")).toEqual(["--workspace", "-n"]);
    expect(byKind("operator")).toEqual(["2>&1", "&&"]);
    expect(byKind("comment")).toEqual(["# 检查提交"]);

    const hashTable = "[pscustomobject]@{ f=$_.Name; u=(Select-String -Path a.rs).Count }";
    const hashCmdlets = tokenizeShellCommand(hashTable)
      .filter((t) => t.kind === "cmdlet")
      .map((t) => t.text);
    expect(hashCmdlets).toEqual(["Select-String"]);
  });

  it("按 syntax 区分双引号转义规则：PowerShell 仅认反引号且不被尾反斜杠吞掉闭合引号，POSIX 认反斜杠", () => {
    const psCmd = 'Get-ChildItem "C:\\Users\\demo\\" | Select-Object -First 5';
    const psTokens = tokenizeShellCommand(psCmd, "powerShell");
    expect(psTokens.map((t) => t.text).join("")).toBe(psCmd);
    expect(psTokens.filter((t) => t.kind === "string").map((t) => t.text)).toEqual(['"C:\\Users\\demo\\"']);
    expect(psTokens.filter((t) => t.kind === "cmdlet").map((t) => t.text)).toEqual([
      "Get-ChildItem",
      "Select-Object",
    ]);
    expect(psTokens.filter((t) => t.kind === "flag").map((t) => t.text)).toEqual(["-First"]);

    const posixCmd = 'echo "a\\"b" | wc -c';
    const posixTokens = tokenizeShellCommand(posixCmd, "posix");
    expect(posixTokens.map((t) => t.text).join("")).toBe(posixCmd);
    expect(posixTokens.filter((t) => t.kind === "string").map((t) => t.text)).toEqual(['"a\\"b"']);
    expect(posixTokens.filter((t) => t.kind === "cmdlet").map((t) => t.text)).toEqual(["echo", "wc"]);
  });

  it("超长命令自动退回单一 plain 片段以避免 DOM 膨胀", () => {
    const longCmd = `echo ${"a".repeat(5000)}`;
    expect(tokenizeShellCommand(longCmd)).toEqual([{ kind: "plain", text: longCmd }]);
  });
});
