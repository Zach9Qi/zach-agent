"""隔离 git 钩子注入的 GIT_* 仓库定位环境变量，并提供共享轻量模板仓库以加速隔离单测。"""
from __future__ import annotations

import atexit
import os
import shutil
import subprocess
import tempfile
import unittest
from contextlib import contextmanager
from pathlib import Path
from unittest import mock

GIT_LOCAL_ENV_VARS = frozenset({
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_SUPER_PREFIX",
})

_EMPTY_TPL_TMP: tempfile.TemporaryDirectory[str] | None = None
_EMPTY_TPL_REPO: Path | None = None
_INIT_TPL_TMP: tempfile.TemporaryDirectory[str] | None = None
_INIT_TPL_REPO: Path | None = None
_INIT_TPL_SHA: str = ""


def clean_git_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if k not in GIT_LOCAL_ENV_VARS}
    if extra:
        env.update(extra)
    return env


@contextmanager
def isolated_git_env():
    """临时清空进程级 GIT_* 仓库定位变量，同时保护测试子进程与被测 core.git。"""
    with mock.patch.dict(os.environ, clean_git_env(), clear=True):
        yield


def _cleanup_templates() -> None:
    global _EMPTY_TPL_TMP, _EMPTY_TPL_REPO, _INIT_TPL_TMP, _INIT_TPL_REPO, _INIT_TPL_SHA
    for tmp in (_EMPTY_TPL_TMP, _INIT_TPL_TMP):
        if tmp is not None:
            tmp.cleanup()
    _EMPTY_TPL_TMP = _EMPTY_TPL_REPO = None
    _INIT_TPL_TMP = _INIT_TPL_REPO = None
    _INIT_TPL_SHA = ""


def _empty_template_repo() -> Path:
    """进程内仅初始化一次极简空 git 仓库（无 hooks/*.sample 冗余文件），供各用例 copytree 隔离复用。"""
    global _EMPTY_TPL_TMP, _EMPTY_TPL_REPO
    if _EMPTY_TPL_REPO is None or not _EMPTY_TPL_REPO.is_dir():
        _EMPTY_TPL_TMP = tempfile.TemporaryDirectory()
        atexit.register(_cleanup_templates)
        repo = Path(_EMPTY_TPL_TMP.name) / "empty"
        repo.mkdir()
        env = clean_git_env()
        # --template= 跳过复制 14 个 .sample 钩子文件；直接追加 .git/config 省去 4 次 git config 子进程
        subprocess.run(["git", "init", "--template=", "-b", "main"], cwd=repo, check=True, capture_output=True, env=env)
        cfg = repo / ".git" / "config"
        cfg.write_text(
            cfg.read_text(encoding="utf-8")
            + "\n[user]\n\tname = Test\n\temail = t@example.com\n[gc]\n\tauto = 0\n[commit]\n\tgpgsign = false\n",
            encoding="utf-8",
        )
        _EMPTY_TPL_REPO = repo
    return _EMPTY_TPL_REPO


def clone_empty_git_repo(dest: Path) -> Path:
    """将极简空 git 仓库复制到 dest（dest 可以已存在为空目录或尚未创建），返回 dest。"""
    shutil.copytree(_empty_template_repo(), dest, dirs_exist_ok=True)
    return dest


def clone_initial_git_repo(dest: Path) -> tuple[Path, str]:
    """将含单条 README.md 初始提交的极简 git 仓库复制到 dest，返回 (dest, HEAD SHA)。"""
    global _INIT_TPL_TMP, _INIT_TPL_REPO, _INIT_TPL_SHA
    if _INIT_TPL_REPO is None or not _INIT_TPL_REPO.is_dir():
        _INIT_TPL_TMP = tempfile.TemporaryDirectory()
        atexit.register(_cleanup_templates)
        repo = Path(_INIT_TPL_TMP.name) / "initial"
        clone_empty_git_repo(repo)
        (repo / "README.md").write_text("init\n", encoding="utf-8")
        env = clean_git_env()
        subprocess.run(["git", "add", "."], cwd=repo, check=True, capture_output=True, env=env)
        subprocess.run(["git", "commit", "-m", "chore: 初始化"], cwd=repo, check=True, capture_output=True, env=env)
        _INIT_TPL_SHA = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=repo, text=True, env=env
        ).strip()
        _INIT_TPL_REPO = repo
    shutil.copytree(_INIT_TPL_REPO, dest, dirs_exist_ok=True)
    return dest, _INIT_TPL_SHA


class IsolatedGitTestCase(unittest.TestCase):
    """凡在临时目录创建/操作 git 仓库的自测类继承本基类，避免在 worktree 钩子环境下串库。"""

    def setUp(self) -> None:
        super().setUp()
        patcher = mock.patch.dict(os.environ, clean_git_env(), clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)
