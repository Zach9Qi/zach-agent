//! ADR-0028 内置 7 类高危命令拦截基线规则引擎（原始级、管道级与单命令级）。

mod delete;
mod disk;
mod fork_bomb;
mod perm;
mod pipeline;

pub(crate) use delete::is_dangerous_delete_target;
pub(crate) use disk::detect_raw_device_redirection;
pub(crate) use fork_bomb::detect_fork_bomb;
pub(crate) use pipeline::{
    PipelineStageRoles, check_pipeline_baseline, contains_downloader_word, is_remote_downloader,
    is_script_interpreter, is_stream_decoder,
};

use crate::powershell_baseline::{check_powershell_single_command, split_escaped_whitespace};
use crate::unwrap::{extract_effective_command_for, normalize_posix_dash_flag};
use crate::{HighRiskCategory, HighRiskMatch, ParsedSimpleCommand, ShellSyntax};

/// 单命令级高危基线分发入口：覆盖裸设备重定向、PowerShell 专项、破坏性删除、磁盘格式化、关机重启与提权/根目录权限变更。
pub(crate) fn check_single_command_baseline(
    cmd: &ParsedSimpleCommand,
    syntax: ShellSyntax,
    matches: &mut Vec<HighRiskMatch>,
) {
    // 裸设备重定向写入检测（例如 `> /dev/sda`、`> \\.\PhysicalDrive0`，排除 `/dev/null`）
    if let Some(dev_target) = detect_raw_device_redirection(&cmd.raw, syntax) {
        matches.push(HighRiskMatch {
            category: HighRiskCategory::DiskFormatOrRawWrite,
            snippet: cmd.raw.clone(),
            reason: format!("禁止重定向直接写入裸设备 `{dev_target}`"),
        });
    }

    let effective = extract_effective_command_for(&cmd.tokens, syntax);
    let Some(prog) = cmd
        .normalized_program
        .as_deref()
        .or(effective.program.as_deref())
    else {
        return;
    };
    let args = effective.args;

    if check_powershell_single_command(prog, &cmd.raw, args, matches) {
        return;
    }

    match prog {
        // 1. 破坏性递归删除
        "rm" => delete::check_rm_command(&cmd.raw, &split_escaped_whitespace(args), matches),
        "del" | "erase" => delete::check_windows_recursive_delete_command(
            &cmd.raw,
            &split_escaped_whitespace(args),
            "禁止使用 `del /s` 递归删除根盘符、家目录或跨工作区目录",
            matches,
        ),
        "rd" | "rmdir" => delete::check_windows_recursive_delete_command(
            &cmd.raw,
            &split_escaped_whitespace(args),
            "禁止使用 `rd /s` 递归删除根盘符、家目录或上级目录",
            matches,
        ),

        // 2. 磁盘格式化、分区或裸设备写入
        p if disk::check_disk_command(p, &cmd.raw, args, matches) => {}

        // 3. 系统关机与重启
        "shutdown" | "reboot" | "halt" | "poweroff" | "stop-computer" | "restart-computer" => {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::SystemPowerControl,
                snippet: cmd.raw.clone(),
                reason: format!("禁止执行系统关机或重启命令 `{prog}`"),
            });
        }
        "init" | "telinit" => {
            if args
                .iter()
                .find(|a| normalize_posix_dash_flag(a).is_none())
                .is_some_and(|level| level == "0" || level == "6")
            {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::SystemPowerControl,
                    snippet: cmd.raw.clone(),
                    reason: "禁止通过 `init 0/6` 关闭或重启系统".to_owned(),
                });
            }
        }
        "systemctl" => {
            if args
                .iter()
                .any(|a| matches!(a.as_str(), "poweroff" | "reboot" | "halt"))
            {
                matches.push(HighRiskMatch {
                    category: HighRiskCategory::SystemPowerControl,
                    snippet: cmd.raw.clone(),
                    reason: "禁止通过 `systemctl` 关机或重启系统".to_owned(),
                });
            }
        }

        // 4. 提权与系统根目录破坏性权限变更
        "sudo" | "su" | "doas" | "runas" | "pkexec" | "gsudo" => {
            matches.push(HighRiskMatch {
                category: HighRiskCategory::PrivilegeEscalationOrRootPerm,
                snippet: cmd.raw.clone(),
                reason: format!("禁止执行提权命令 `{prog}`"),
            });
        }
        "chmod" => perm::check_chmod_command(&cmd.raw, args, matches),
        "chown" => perm::check_chown_command(&cmd.raw, args, matches),
        "icacls" | "takeown" => perm::check_windows_perm_command(&cmd.raw, args, matches),

        _ => {}
    }
}
