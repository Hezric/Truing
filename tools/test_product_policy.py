from unittest import TestCase, main
from unittest.mock import patch

import product_policy as policy


class BotPolicy(TestCase):
    def test_only_verified_bot_updates_can_use_long_titles(self):
        login = "dependabot[bot]"
        sha = "a" * 40
        title = "chore(deps): bump commit-check/commit-check-action from 2.18.2 to 2.18.3 in the actions group"
        commit = {
            "sha": sha,
            "author": {"login": login},
            "committer": {"login": "web-flow"},
            "commit": {"verification": {"verified": True}},
        }
        with patch.object(policy, "github", return_value=commit):
            policy.message(title, True, sha, login)
            policy.message("chore(deps): bump requests", True, sha, login)
            with self.assertRaises(SystemExit):
                policy.message("chore(deps): bump requests", True, sha, "human")
            pull = {"user": {"login": login}, "merged": True, "merge_commit_sha": sha}
            for actor in (login, "human"):
                pull["user"]["login"] = actor
                with patch.object(policy, "github", side_effect=[commit, pull]):
                    self.assertEqual(policy.verified_update(title + " (#42)", sha, False, None),
                                     actor == login)
            for actor in ("human", "github-actions[bot]"):
                with self.assertRaises(SystemExit):
                    policy.message(title, True, sha, actor)
            for key, value in (("sha", "b" * 40), ("author", None),
                               ("committer", {"login": "human"}),
                               ("commit", {"verification": {"verified": False}})):
                with patch.object(policy, "github", return_value={**commit, key: value}):
                    with self.assertRaises(SystemExit):
                        policy.message(title, True, sha, login)
            with self.assertRaises(SystemExit):
                policy.message("feat(app): " + "x" * 80, True, sha, login)
            with self.assertRaises(SystemExit):
                policy.message(title, True)

    def test_push_requires_an_associated_bot_pull_at_the_same_head(self):
        sha = "a" * 40
        bot = {"login": "dependabot[bot]"}
        commit = {"sha": sha, "author": bot, "committer": {"login": "web-flow"},
                  "commit": {"verification": {"verified": True}}}
        for login, head, allowed in [(bot, sha, True), (bot, "b" * 40, False),
                                     ({"login": "human"}, sha, False)]:
            with self.subTest(login=login, head=head), patch.object(
                policy, "github", side_effect=[commit, [{"user": login, "head": {"sha": head}}]]
            ):
                self.assertEqual(policy.verified_update("chore(deps-dev): bump a", sha, False, None), allowed)

    def test_git_fast_paths(self):
        import pathlib
        import tempfile

        root = pathlib.Path(__file__).resolve().parent.parent
        self.assertTrue(policy._local_state_ignored(root))
        tracked = policy._git_tracked_files(root)
        self.assertIn("README.md", tracked)
        self.assertIn("README.zh-CN.md", tracked)
        self.assertFalse(any(p.startswith(".local-state/") for p in tracked))
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            (tmp_path / ".gitignore").write_text("/.local-state/\n", encoding="utf8")
            self.assertTrue(policy._local_state_ignored(tmp_path))
            with patch("subprocess.check_output", return_value=b"a.md\x00b.md\x00"):
                self.assertEqual(policy._git_tracked_files(tmp_path), ["a.md", "b.md"])


if __name__ == "__main__":
    main()
