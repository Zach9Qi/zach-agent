"""隔离 git 钩子注入的 GIT_* 仓库定位环境变量，防止单测临时仓库污染外层真实 .git/config。"""
from __future__ import annotations

import os
import unittest
from contextlib import contextmanager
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


class IsolatedGitTestCase(unittest.TestCase):
    """凡在临时目录创建/操作 git 仓库的自测类继承本基类，避免在 worktree 钩子环境下串库。"""

    def setUp(self) -> None:
        super().setUp()
        patcher = mock.patch.dict(os.environ, clean_git_env(), clear=True)
        patcher.start()
        self.addCleanup(patcher.stop)
