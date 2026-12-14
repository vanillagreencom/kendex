#!/usr/bin/env bash
# bash-runtime: 3.2
# Inputs: skills/github-repository-settings/SKILL.md, skills/github-repository-settings/scripts/,
# skills/github-repository-settings/schemas/, tools/ci-job-set,
# skills/review-gate/SKILL.md, skills/review-gate/scripts/validate-standard.sh,
# skills/bot-instructions/SKILL.md, skills/bot-instructions/scripts/,
# skills/bot-instructions/schemas/, tools/tests/fixtures/review-predecessor/.
set -euo pipefail
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE
export MSYS=winsymlinks:nativestrict
export PYTHONDONTWRITEBYTECODE=1
SCRIPT_DIR="$(cd -- "$(dirname -- "$0")" && pwd -P)"
TMP_ROOT="$(mktemp -d)" || { echo 'github-repository-settings-test: scratch=mktemp-failed' >&2; exit 1; }
[[ -d $TMP_ROOT && ! -L $TMP_ROOT ]] || { echo 'github-repository-settings-test: scratch=not-a-directory' >&2; exit 1; }
TMP_ROOT="$(cd -- "$TMP_ROOT" && pwd -P)" || { echo 'github-repository-settings-test: scratch=resolve-failed' >&2; exit 1; }
trap 'rm -rf -- "${TMP_ROOT:?}"' EXIT

python3 -B - "$SCRIPT_DIR/../.." "$TMP_ROOT" "$BASH" <<'PY'
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

skills = Path(sys.argv[1]).resolve()
predecessor_fixture = skills.parent / "tools/tests/fixtures/review-predecessor"
scratch = Path(sys.argv[2])
bash = sys.argv[3]
environment = {key: os.environ[key] for key in ("PATH", "SYSTEMROOT", "MSYS") if key in os.environ}
environment["PYTHONDONTWRITEBYTECODE"] = "1"
environment["GIT_CEILING_DIRECTORIES"] = str(scratch)
agents_bytes = b"# Local rules\n\nKeep this prefix.\n\n## Code Review Rules\n\nHand edit.\n\n## Other rules\n\nKeep this suffix.\n"


def install_predecessor(target, *, renderer=False):
    shutil.copytree(predecessor_fixture, target)
    inner = target / "scripts/bot-instructions"
    if renderer:
        source = skills / "github-repository-settings/scripts"
        shutil.copytree(source / "lib", target / "scripts/lib",
                        ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copyfile(source / "bot-instructions", inner)
        shutil.copyfile(source.parent / "schemas/repo-toml.md", target / "schemas/repo-toml.md")
    inner.chmod(0o755)


def fixture(name):
    root = scratch / name
    installed = root / "catalog"
    for package in ("github-repository-settings", "review-gate"):
        shutil.copytree(skills / package, installed / package,
                        ignore=shutil.ignore_patterns("tests", "__pycache__"))
    (root / "kendex.toml").write_text('''[bot-instructions]
schema = 1
[bot-instructions.repo]
name = "fixture"
summary = "A repository fixture."
[bot-instructions.bots]
codex = true
copilot = true
coderabbit = false
qodo = false
qodo_best_practices = false
qodo_review_md = false
macroscope = false
''')
    (root / "AGENTS.md").write_bytes(agents_bytes)
    (root / "unrelated.bin").write_bytes(bytes(range(256)))
    for arguments in (("init", "-q"), ("config", "gc.auto", "0"),
                      ("config", "maintenance.auto", "false"), ("add", "-A")):
        subprocess.run(["git", "-C", str(root), *arguments], env=environment,
                       check=True, capture_output=True)
    result = subprocess.run([str(installed / "github-repository-settings/scripts/bot-instructions"),
                             "adopt", "--repo", str(root), "--output", "local"],
                            env=environment, capture_output=True, text=True)
    assert result.returncode == 1 and "agents-region:" in result.stderr, result
    # Unit fixtures model an already armed scope; lifecycle proof uses real core.
    record = root / ".git/kendex/armed/github-repository-settings/-record"
    record.parent.mkdir(parents=True)
    record.write_text("fixture\n")
    return root


def launcher(root):
    return root / "catalog/github-repository-settings/scripts/github-repository-settings"


def invoke(root, verb, *args, setting="off", library=False, extra_env=None):
    env = dict(environment)
    if setting is not None:
        env["GITHUB_STANDARD_BOT_REVIEW"] = setting
    env.update(extra_env or {})
    command = ([str(root / "catalog/github-repository-settings/scripts/bot-instructions")]
               if library else [bash, str(launcher(root))])
    return subprocess.run([*command, verb, "--repo", str(root), *args],
                          cwd=scratch, env=env, text=True, capture_output=True)


def snapshot(root):
    return {str(path.relative_to(root)):
            ("link", str(path.readlink())) if path.is_symlink() else
            ("file", path.read_bytes()) if path.is_file() else ("dir", None)
            for path in root.rglob("*")}


def preview(root):
    (root / "AGENTS.md").write_bytes(agents_bytes)
    before = snapshot(root)
    result = invoke(root, "adopt", "--dry-run")
    # This is the library's structured finding used by its existing CLI consumers.
    assert result.returncode == 1 and "agents-region:" in result.stderr, result
    assert snapshot(root) == before


def symlink(root):
    agents = root / "AGENTS.md"
    agents.rename(root / "personal.md")
    agents.symlink_to("personal.md")
    assert agents.is_symlink()
    before = snapshot(root)
    result = invoke(root, "adopt", "--dry-run")
    assert result.returncode == 2, result
    assert snapshot(root) == before


def rendered(root, review="off"):
    result = invoke(root, "render", setting=review)
    assert result.returncode == 0, result


def selection(root):
    before = snapshot(root)
    result = invoke(root, "render")
    assert result.returncode == 0, result
    after = snapshot(root)
    changed = {p for p in before.keys() | after.keys() if before.get(p) != after.get(p)}
    assert changed == {"AGENTS.md"}, changed
    original = before["AGENTS.md"][1]
    current = (root / "AGENTS.md").read_bytes()
    assert current.split(b"## Code Review Rules")[0] == original.split(b"## Code Review Rules")[0]
    assert current.split(b"## Other rules")[1] == original.split(b"## Other rules")[1]
    assert b"catalog/github-repository-settings/SKILL.md#doctrine" in current
    rendered(root, "on")
    assert (root / ".github/copilot-instructions.md").is_file()
    assert (root / ".github/instructions/code-review.md").is_file()
    for path in (".coderabbit.yaml", ".pr_agent.toml", "best_practices.md", "REVIEW.md", ".macroscope"):
        assert not (root / path).exists(), path
    # Existing remote files stay outside local output, even when edited.
    remote = root / ".github/copilot-instructions.md"
    remote.write_text(remote.read_text() + "\nPersonal edit.\n")
    before = snapshot(root)
    rendered(root)
    after = snapshot(root)
    assert {p for p in before.keys() | after.keys() if before.get(p) != after.get(p)} == {"AGENTS.md"}
    assert remote.read_bytes() == before[".github/copilot-instructions.md"][1]


def equality(root):
    for review, output in (("off", "local"), ("on", "full")):
        rendered(root, review)
        actual = snapshot(root)
        result = invoke(root, "render", "--output", output, library=True)
        assert result.returncode == 0, result
        assert snapshot(root) == actual


def checking(root):
    rendered(root)
    for stale in (False, True):
        if stale:
            path = root / "AGENTS.md"
            path.write_text(path.read_text().replace("SKILL.md#doctrine", "missing.md"))
        before = snapshot(root)
        result = invoke(root, "check", "--json")
        assert result.returncode == (1 if stale else 0), result
        if not stale:
            assert json.loads(result.stdout) == {"version": 1, "paths": []}
        assert snapshot(root) == before


def assert_not_adopted(result):
    assert result.returncode == 0, result
    assert result.stdout == "", result
    # Command callers consume these diagnostic records, not the English line.
    assert result.stderr.splitlines()[0] == "github-repository-settings: not-adopted=unset", result
    assert "bot-instructions:" not in result.stderr, result


def adoption(root):
    rendered(root, "off")
    # A previous local render does not stand in for an explicitly chosen mode.
    path = root / "AGENTS.md"
    original = path.read_text()
    assert original.count("SKILL.md#doctrine") == 1
    path.write_text(original.replace("SKILL.md#doctrine", "missing.md"))
    assert path.read_text() != original
    subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
    # A leftover GITHUB_STANDARD_CHECK_LOCATION, which earlier setups
    # required, adopts nothing.
    leftover = {"GITHUB_STANDARD_CHECK_LOCATION": "hosted"}
    for review, status in ((None, 0), ("", 0), ("on", 1), ("off", 1)):
        for args in ((), ("--staged",)):
            before = snapshot(root)
            result = invoke(root, "check", "--json", *args, setting=review, extra_env=leftover)
            if status == 0:
                assert_not_adopted(result)
            else:
                assert result.returncode == status, (review, result)
            assert snapshot(root) == before

def declared_check(root):
    record = root / ".git/kendex/armed/github-repository-settings/-record"
    record.unlink()
    manifest = root / "kendex.toml"
    original = manifest.read_text()
    manifest.write_text("is_source_catalog = true\n")
    project_manifest = root / "kendex-local.toml"
    project_manifest.write_text(original + '\n[skills.github-repository-settings]\nsource = "cat"\n')
    settings_file = root / "kendex.settings.toml"
    for mode, edited in (("off", "AGENTS.md"), ("on", ".github/copilot-instructions.md")):
        settings_file.write_text(f'[env]\nGITHUB_STANDARD_BOT_REVIEW = "{mode}"\n')
        result = invoke(root, "setup-install", setting=None)
        assert result.returncode == 0, result
        subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
        result = invoke(root, "check", "--json", setting=None)
        assert result.returncode == 0, (mode, result)
        assert bool(json.loads(result.stdout)["paths"]) == (mode == "on"), result
        path = root / edited
        before = path.read_bytes()
        if mode == "on":
            path.write_bytes(before + b"\nHand edit.\n")
        else:
            assert b"SKILL.md#doctrine" in before
            path.write_bytes(before.replace(b"SKILL.md#doctrine", b"missing.md"))
        settings_file.write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = ""\n')
        assert_not_adopted(invoke(root, "check", "--json", setting=None))
        clean = invoke(root, "check", "--staged", "--json", setting=None)
        assert (clean.returncode, clean.stdout) == (0, result.stdout), clean
        assert invoke(root, "check", setting=mode).returncode == 1
        path.write_bytes(before)
    subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
    project_manifest.write_text("[invalid")
    refused = invoke(root, "check", setting="on")
    assert refused.returncode != 0 and "kendex-local.toml: not valid TOML" in refused.stderr, refused
    assert not record.exists()


def explicit_full_check(root):
    config = root / "kendex.toml"
    config.write_text(config.read_text().replace("copilot = true", "copilot = false"))
    rendered(root, "on")
    subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
    commit = ["git", "-C", str(root), "-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
              "commit", "-qam", "full review output"]
    subprocess.run(commit, env=environment, check=True)
    doctrine = root / ".github/instructions/code-review.md"
    for change in ("whole-file", "orphan", "remove"):
        subprocess.run(["git", "-C", str(root), "restore", "--source=HEAD", "--staged", "--worktree", "--", "."],
                       env=environment, check=True)
        if change == "orphan":
            config.write_text('[skills.github-repository-settings]\nsource = "cat"\n')
            finding = "orphan:"
        else:
            if change == "remove":
                (root / "AGENTS.md").write_bytes(agents_bytes)
            doctrine.unlink()
            finding = "drift:"
        subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
        for args in ((), ("--staged",)):
            assert_not_adopted(invoke(root, "check", "--json", *args, setting=None))
            result = invoke(root, "check", "--json", *args, setting="on")
            assert result.returncode == 1 and finding in result.stderr, (change, args, result)


def isolated_imports(root):
    rendered(root, "on")
    # Invalid Python source fails an import without executing any candidate code.
    for name in ("pathlib.py", "sitecustomize.py"):
        (root / name).write_text("[[[\n")
    subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
    for args in ((), ("--staged",)):
        result = invoke(root, "check", "--json", *args, setting="on", extra_env={"PYTHONPATH": str(root)})
        assert result.returncode == 0 and not result.stderr and json.loads(result.stdout)["paths"], result


def trusted_check(root):
    enclosing = scratch / "trusted-enclosing"
    enclosing.mkdir()
    root.rename(enclosing / root.name)
    root = enclosing / root.name
    (root / ".git").rename(enclosing / ".git")
    (enclosing / "kendex.settings.toml").write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\n')
    trusted = scratch / "trusted-packages/github-repository-settings"
    shutil.copytree(skills / "github-repository-settings", trusted,
                    ignore=shutil.ignore_patterns("tests", "__pycache__"))
    spec = root / "catalog/github-repository-settings"
    legacy = root / "catalog/bot-instructions"
    install_predecessor(legacy)
    (legacy / "SKILL.md").rename(legacy / "SKILL.md.disabled")
    planted = b"#!/bin/sh\nprintf 'candidate executable ran\\n' >&2\nexit 42\n"
    for path in (launcher(root), spec / "scripts/bot-instructions",
                 legacy / "scripts/bot-instructions"):
        path.write_bytes(planted)

    def check():
        return subprocess.run([bash, str(trusted / "scripts/github-repository-settings"),
                               "check", "--repo", str(root), "--spec", str(spec), "--json"],
                              cwd=trusted, env=dict(environment, GITHUB_STANDARD_BOT_REVIEW="on", PYTHONPATH=str(root)),
                              capture_output=True, text=True)

    settings_file = root / "kendex.settings.toml"
    settings_file.write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "off"\n')
    render = subprocess.run([str(trusted / "scripts/bot-instructions"), "render", "--repo", str(root),
                             "--spec", str(spec), "--output", "local"], env=environment,
                            capture_output=True, text=True)
    assert render.returncode == 0, render
    for command in (("add", "-A"), ("-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
                                   "commit", "-qm", "trusted settings")):
        subprocess.run(["git", "-C", str(enclosing), *command], env=environment, check=True)
    # Candidate executables above must stay planted for trusted reads. Run
    # the staged comparison through the same trusted source via its local copy.
    for name in ("github-repository-settings", "bot-instructions"):
        path = spec / "scripts" / name
        path.write_bytes((trusted / "scripts" / name).read_bytes())
    assert invoke(root, "check", "--staged", "--json", setting=None).returncode == 0
    for name in ("github-repository-settings", "bot-instructions"):
        (spec / "scripts" / name).write_bytes(planted)
    settings_file.write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\n')
    subprocess.run(["git", "-C", str(root), "add", "kendex.settings.toml"], env=environment, check=True)
    result = check()
    assert result.returncode == 0 and json.loads(result.stdout) == {"version": 1, "paths": []}, result
    agents = root / "AGENTS.md"
    agents.write_bytes(agents.read_bytes().replace(b"SKILL.md#doctrine", b"missing.md"))
    result = check()
    assert result.returncode == 1 and "drift:" in result.stderr, result
    settings_file.write_text("")
    (root / "pathlib.py").write_text("[[[\n")
    subprocess.run(["git", "-C", str(root), "-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
                    "commit", "-qam", "choose standalone output"], env=environment, check=True)
    result = check()
    assert result.returncode == 2 and not result.stdout, result
    assert result.stderr.splitlines()[0] == "github-repository-settings: legacy-checker-required=bot-instructions", result
    (legacy / "SKILL.md.disabled").write_bytes(b"\xff")
    result = check()
    assert result.returncode == 2 and result.stderr.startswith("github-repository-settings: legacy-doctrine-failed="), result


def staged(root):
    # Expected output and exit classes are independent of the wrapper's selection.
    for name, status, review, private, process, output, nested in (
        ("clean", 0, "off", "", {}, "local", None),
        ("stale", 1, "off", "", {}, "local", None),
        ("incomplete", 2, "off", "", {}, "local", None),
        ("absent-settings", 0, None, "", {}, "full", None),
        ("private", 0, "on", "GITHUB_STANDARD_BOT_REVIEW=off\n", {}, "local", None),
        ("process", 0, "off", "GITHUB_STANDARD_BOT_REVIEW=off\n",
         {"GITHUB_STANDARD_BOT_REVIEW": "on", "KENDEX_ENV_FILE": "process.env"}, "full", None),
        ("nested-tracked", 0, "off", "", {}, "full", "tracked"),
        ("nested-untracked", 0, "off", "", {}, "full", "untracked"),
        ("nested-private", 0, "off", "", {}, "local", "private"),
        ("nested-deleted", 0, "off", "", {}, "local", "deleted"),
        ("nested-symlink", 2, "off", "", {}, "local", "symlink"),
        ("root-symlink", 2, "on", "", {}, "local", None),
        ("root-symlink-explicit", 0, "on", "", {"REVIEW_GATE_SETTINGS_FILE": "explicit.toml"},
         "local", None),
        ("root-symlink-defaults", 0, "on", "", {"REVIEW_GATE_SETTINGS_FILE": "/dev/null"},
         "full", None),
    ):
        config = root / "kendex.settings.toml"
        config.unlink(missing_ok=True)
        if review is not None:
            config.write_text(f'[env]\nGITHUB_STANDARD_BOT_REVIEW = "{review}"\n'
                              'KENDEX_ENV_FILE = "staged.env"\n')
        (root / "staged.env").write_text(private)
        (root / "tree.env").write_text("GITHUB_STANDARD_BOT_REVIEW=on\n")
        (root / "process.env").write_text("GITHUB_STANDARD_BOT_REVIEW=off\n")
        (root / "explicit.toml").write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "off"\n')
        nested_config = root / ".kendex/settings.toml"
        if nested is not None:
            nested_config.parent.mkdir(exist_ok=True)
            nested_config.write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\n'
                                     'KENDEX_ENV_FILE = "nested.env"\n')
            (root / "nested.env").write_text("GITHUB_STANDARD_BOT_REVIEW=off\n" if nested == "private" else "")
        else:
            nested_config.unlink(missing_ok=True)
        link = nested_config if nested == "symlink" else config if name.startswith("root-symlink") else None
        if link is not None:
            target = root / "linked-settings.toml"
            target.write_bytes(link.read_bytes())
            link.unlink()
            link.symlink_to("../linked-settings.toml" if link == nested_config else "linked-settings.toml")
            assert link.is_symlink(), name
        rendered(root, "on" if output == "full" else "off")
        if name == "stale":
            path = root / "AGENTS.md"
            path.write_text(path.read_text().replace("SKILL.md#doctrine", "missing.md"))
        subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
        if nested == "deleted":
            subprocess.run(["git", "-C", str(root), "-c", "user.name=Fixture", "-c",
                            "user.email=fixture@example.invalid", "commit", "-qm", "nested settings"],
                           env=environment, check=True, capture_output=True)
        if nested in ("untracked", "deleted"):
            subprocess.run(["git", "-C", str(root), "rm", "--cached", ".kendex/settings.toml"],
                           env=environment, check=True, capture_output=True)
        elif nested is not None and nested != "symlink":
            nested_config.write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "off"\n'
                                     'KENDEX_ENV_FILE = "tree.env"\n')
        if name == "incomplete":
            # A staged package deletion leaves the doctrine unavailable.
            subprocess.run(["git", "-C", str(root), "rm", "--cached", "catalog/github-repository-settings/SKILL.md"],
                           env=environment, check=True, capture_output=True)
        config.write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "on"\nKENDEX_ENV_FILE = "tree.env"\n')
        before = snapshot(root)
        result = invoke(root, "check", "--staged", "--json", setting=None, extra_env=process)
        if name in ("absent-settings", "root-symlink-defaults"):
            assert_not_adopted(result)
            assert snapshot(root) == before, name
            continue
        if status == 2 and link is not None:
            assert result.returncode == status and result.stdout == "", (name, result)
            # Command callers read the shared diagnostics protocol.
            assert result.stderr.splitlines()[0] == f"review-gate-error=settings-index-mode value={link.relative_to(root)}", (name, result)
            assert snapshot(root) == before, name
            continue
        expected = invoke(root, "check", "--staged", "--json", "--output", output, library=True)
        assert result.returncode == expected.returncode == status, (name, result, expected)
        assert result.stdout == expected.stdout, (name, result, expected)
        # The check-report protocol is consumed by command callers.
        assert result.stderr == expected.stderr, (name, result)
        assert snapshot(root) == before, name
    for verb, args in (("render", ()), ("adopt", ("--dry-run",))):
        before = snapshot(root)
        result = invoke(root, verb, "--staged", *args)
        assert result.returncode == 2 and "usage=--staged\n" in result.stderr, result
        assert snapshot(root) == before


def settings(root):
    # The setting has no default: check reads an unset value as not adopted,
    # so every write refuses it.
    for verb, args, review, status in (("adopt", ("--dry-run",), None, 2),
                                       ("adopt", ("--dry-run",), "", 2),
                                       ("adopt", ("--dry-run",), "off", 1),
                                       ("render", (), None, 2), ("render", (), "", 2),
                                       ("render", (), "off", 0),
                                       ("setup-install", (), None, 2),
                                       ("setup-install", (), "", 2)):
        before = snapshot(root)
        result = invoke(root, verb, *args, setting=review)
        assert result.returncode == status, (verb, review, result)
        if status == 2:
            assert "setting=GITHUB_STANDARD_BOT_REVIEW\n" in result.stderr, (verb, review, result)
        if verb == "adopt" or status == 2:
            assert snapshot(root) == before
    # A leftover GITHUB_STANDARD_CHECK_LOCATION is ignored whatever it holds.
    (root / "kendex.settings.toml").write_text('[env]\nGITHUB_STANDARD_CHECK_LOCATION = "invalid"\n'
                                               'GITHUB_STANDARD_BOT_REVIEW = "on"\n')
    result = invoke(root, "render", setting=None)
    assert result.returncode == 0 and (root / ".github/copilot-instructions.md").exists(), result
    result = invoke(root, "check", setting=None)
    assert result.returncode == 0 and "setting=" not in result.stderr, result
    result = invoke(root, "render", setting="invalid")
    assert result.returncode == 2 and "setting=GITHUB_STANDARD_BOT_REVIEW\n" in result.stderr, result
    (root / "kendex.settings.toml").write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = true\n')
    assert invoke(root, "render").returncode == 2
    for failure in ("syntax", "unreadable", "bot-instructions", "settings-library"):
        broken = fixture(f"settings-{failure}")
        if failure == "syntax":
            (broken / "kendex.settings.toml").write_text('[env]\nOTHER = true\n')
        elif failure == "unreadable":
            (broken / "kendex.settings.toml").symlink_to("missing-settings.toml")
        elif failure == "bot-instructions":
            (broken / "catalog/github-repository-settings/scripts/bot-instructions").unlink()
        else:
            (broken / "catalog/github-repository-settings/scripts/lib/settings.sh").unlink()
        subprocess.run(["git", "-C", str(broken), "add", "-A"], env=environment, check=True)
        for args in ((), ("--staged",)):
            before = snapshot(broken)
            result = invoke(broken, "check", *args, setting=None)
            assert result.returncode == 2, (failure, args, result)
            assert "github-repository-settings: not-adopted=" not in result.stderr, result
            assert snapshot(broken) == before


def unconfigured(root):
    (root / "kendex.toml").write_text("schema = 7\n")
    (root / "AGENTS.md").write_bytes(agents_bytes)
    subprocess.run(["git", "-C", str(root), "add", "-A"], env=environment, check=True)
    before = snapshot(root)
    old = ["bot-instructions: unconfigured=kendex.toml", "bot-instructions: renders=none"]
    new = ["github-repository-settings: unconfigured=kendex.toml",
           "github-repository-settings: renders=none"]
    for verb, options, expected in (
        ("check", (), old + new),
        ("render", (), old + new),
        ("check", ("--staged",), old),
        ("render", ("--discover",), old),
    ):
        result = invoke(root, verb, *options, setting="on")
        assert result.returncode == 0 and result.stdout.splitlines()[:len(expected)] == expected, result
        assert snapshot(root) == before
    result = invoke(root, "check", "--json", setting="on")
    assert result.returncode == 0 and json.loads(result.stdout) == {"version": 1, "paths": []}, result
    for options in ((), ("--json",)):
        result = invoke(root, "check", *options, setting=None)
        assert result.returncode == 0 and not result.stdout, result
        assert result.stderr.splitlines()[0] == "github-repository-settings: not-adopted=unset", result
    result = invoke(root, "adopt", "--dry-run", setting="on")
    assert result.returncode == 2 and result.stderr.splitlines()[:2] == old, result
    assert snapshot(root) == before

    sample = fixture(f"{root.name}-orphan")
    rendered(sample, "on")
    (sample / "kendex.toml").write_text("schema = 7\n")
    before = snapshot(sample)
    result = invoke(sample, "render", setting="on")
    assert result.returncode == 1 and any(line.startswith("orphan:") for line in result.stderr.splitlines()), result
    assert not any(": unconfigured=" in line for line in result.stdout.splitlines()), result
    assert snapshot(sample) == before


def standalone(root):
    install_predecessor(root / "catalog/bot-instructions", renderer=True)
    # An install left in the working tree can be used to check an unrelated
    # commit. The unconfigured candidate has no marked output to compare.
    (root / "kendex.toml").write_text("schema = 7\n")
    git = ["git", "-C", str(root)]
    subprocess.run([*git, "rm", "-qrf", "--cached", "--", "catalog", "AGENTS.md"],
                   env=environment, check=True)
    subprocess.run([*git, "add", "--", "kendex.toml"], env=environment, check=True)
    result = invoke(root, "check", "--staged", setting=None)
    assert result.returncode == 0 and "bot-instructions: renders=none" in result.stdout.splitlines(), result

    # Expected bytes and reports come from executing the standalone package
    # directly, independent of the wrapper's routing.
    for verb, review, disabled in (("render", None, False), ("render", "", True), ("setup-install", None, False)):
        sample = fixture(f"{root.name}-{verb}-{review}")
        install_predecessor(sample / "catalog/bot-instructions", renderer=True)
        # A line private to the standalone copy shows which doctrine rendered.
        doctrine = sample / "catalog/bot-instructions/SKILL.md"
        text = doctrine.read_text()
        heading = "### rounds\n\n"
        assert text.count(heading) == 1, heading
        planted = "Standalone doctrine line private to this case.\n\n"
        doctrine.write_text(text.replace(heading, heading + planted), newline="")
        if disabled:
            doctrine.rename(doctrine.with_suffix(".md.disabled"))
        legacy = sample / "catalog/bot-instructions/scripts/bot-instructions"

        def direct(*args):
            return subprocess.run([str(legacy), *args, "--repo", str(sample)],
                                  cwd=scratch, env=environment, text=True, capture_output=True)

        result = invoke(sample, verb, setting=review)
        assert result.returncode == 0, (verb, review, result)
        assert (sample / ".github/copilot-instructions.md").is_file(), (verb, review)
        review_file = (sample / ".github/instructions/code-review.md").read_text()
        assert planted.strip() in review_file, (verb, review)
        produced = snapshot(sample)
        again = direct("render")
        assert again.returncode == 0 and snapshot(sample) == produced, (verb, review, again)
        subprocess.run(["git", "-C", str(sample), "add", "-A"], env=environment, check=True)
        for stale in (False, True):
            if stale:
                copilot = sample / ".github/copilot-instructions.md"
                copilot.write_bytes(copilot.read_bytes() + b"\nHand edit.\n")
                subprocess.run(["git", "-C", str(sample), "add", "-A"], env=environment, check=True)
            for args in ((), ("--staged",)):
                result = invoke(sample, "check", "--json", *args, setting=review)
                expected = direct("check", "--json", *args)
                assert result.returncode == expected.returncode == (1 if stale else 0), (args, result, expected)
                assert result.stdout == expected.stdout, (args, result, expected)
                assert stale or json.loads(result.stdout)["paths"], result
            if disabled and not stale:
                # A parked doctrine can be missing on disk after staging it.
                # Only the direct check must refuse while the index has it.
                parked = doctrine.with_suffix(".md.disabled")
                parked_bytes = parked.read_bytes()
                parked.unlink()
                result = invoke(sample, "check", "--json", setting=review)
                assert result.returncode == 2 and result.stderr.startswith("bot-instructions: spec="), result
                result = invoke(sample, "check", "--staged", "--json", setting=review)
                assert (result.returncode, result.stdout) == (0, expected.stdout), result
                parked.write_bytes(parked_bytes)
        if disabled:
            parked = doctrine.with_suffix(".md.disabled")
            parked.unlink()
            subprocess.run(["git", "-C", str(sample), "add", "-A"], env=environment, check=True)
            for args in ((), ("--staged",)):
                result = invoke(sample, "check", *args, setting=review)
                assert result.returncode == 2 and result.stderr.startswith("bot-instructions: spec="), result
        before = snapshot(sample)
        result = invoke(sample, "adopt", "--dry-run", setting=review)
        assert result.returncode == 2 and "setting=GITHUB_STANDARD_BOT_REVIEW\n" in result.stderr, result
        assert snapshot(sample) == before
        (sample / ".git/kendex/armed/github-repository-settings/-record").unlink()
        before = snapshot(sample)
        result = invoke(sample, "render", setting=review)
        assert result.returncode == 2 and "not-set-up=github-repository-settings" in result.stderr, result
        assert snapshot(sample) == before


def write_boundary(root):
    record = root / ".git/kendex/armed/github-repository-settings/-record"
    record.unlink()
    for verb, args in (("render", ()), ("adopt", ()), ("retire", ()),
                       ("retire", ("--dry-run",)), ("retire", ("--json",))):
        before = snapshot(root)
        result = invoke(root, verb, *args)
        assert result.returncode == 2, (verb, args, result)
        if not args:
            assert "not-set-up=github-repository-settings" in result.stderr, result
        assert snapshot(root) == before
    # Core's declared installer may run before core records arming.
    before = snapshot(root)
    result = invoke(root, "setup-install")
    assert result.returncode == 0, result
    assert not record.exists()
    assert {p for p in before.keys() | snapshot(root).keys()
            if before.get(p) != snapshot(root).get(p)} == {"AGENTS.md"}


def retirement(root, command="retire", armed=True):
    rendered(root, "on")
    extra = root / ".github/instructions/personal.instructions.md"
    extra.write_text("Personal review instructions.\n")
    if not armed:
        (root / ".git/kendex/armed/github-repository-settings/-record").unlink()
    before = snapshot(root)
    result = invoke(root, command)
    assert result.returncode == 0, result
    after = snapshot(root)
    # Expected paths are the enabled fixture contract, not the retire discovery.
    assert set(before) - set(after) == {".github/copilot-instructions.md",
                                       ".github/instructions/code-review.md",
                                       ".github/instructions/docs-architecture.instructions.md"}
    for path in set(before) & set(after) - {"AGENTS.md"}:
        assert before[path] == after[path], path
    current = (root / "AGENTS.md").read_bytes()
    assert current.split(b"## Code Review Rules")[0] == agents_bytes.split(b"## Code Review Rules")[0]
    assert current.split(b"## Other rules")[1] == agents_bytes.split(b"## Other rules")[1]
    assert b"generated by" not in current


def automatic_render(root):
    # Both automatic armed render and unarmed render_once use this declaration.
    for name, path, armed in (("file-armed", ".github/copilot-instructions.md", True),
                              ("region-armed", "AGENTS.md", True),
                              ("file-once", ".github/copilot-instructions.md", False),
                              ("region-once", "AGENTS.md", False)):
        sample = fixture(root.name + "-" + name)
        rendered(sample, "on")
        personal = agents_bytes if path == "AGENTS.md" else b"Personal instructions.\n"
        (sample / path).write_bytes(personal)
        if not armed:
            (sample / ".git/kendex/armed/github-repository-settings/-record").unlink()
        result = invoke(sample, "setup-install", setting="on")
        assert result.returncode == 2 and "bot-instructions: render=" in result.stderr, result
        assert (sample / path).read_bytes() == personal, (name, result)


def region_bounds(root):
    # Core supplies a snapshot outside the repository; neither settings nor
    # a worktree arming record licenses this read-only byte-range operation.
    (root / ".git/kendex/armed/github-repository-settings/-record").unlink()
    (root / "catalog/github-repository-settings/scripts/lib/settings.sh").unlink()
    prefix = b"# Prefix\n\n## Code Review Rules\n"
    body = "\nReview café.\n\n".encode()
    suffix = b"## Personal\n\nKeep this.\n"
    for name, raw, status in (("valid", prefix + body + suffix, 0),
                               ("no-heading", b"Personal instructions.\n", 2),
                               ("not-utf8", b"\xff", 2)):
        supplied = scratch / (root.name + "-" + name + ".md")
        supplied.write_bytes(raw)
        before = snapshot(root)
        result = invoke(root, "region-bounds", "--input", str(supplied),
                        setting="invalid")
        assert result.returncode == status, (name, result)
        if status == 0:
            # OwnedRegion consumes exactly this byte range protocol.
            assert result.stdout == f"region bounds\t{len(prefix)}\t{len(prefix + body)}\n", result
            assert result.stderr == "", result
        else:
            assert result.stdout == "" and result.stderr.startswith("bot-instructions: region-input="), result
        assert snapshot(root) == before and supplied.read_bytes() == raw


def arming_states(root, states=None):
    # Core's normal removal reaches plain projects and clones without records;
    # broken metadata/configuration and unreadable records must refuse cleanup.
    states = states or (("clone", 0), ("plain", 0), ("broken-git", 2),
                        ("invalid-config", 2), ("unreadable-record", 2))
    for state, status in states:
        sample = fixture(root.name + "-" + state)
        rendered(sample, "on")
        record = sample / ".git/kendex/armed/github-repository-settings/-record"
        record.unlink()
        if state in ("plain", "broken-git"):
            shutil.rmtree(sample / ".git")
            if state == "broken-git":
                (sample / ".git").write_text("gitdir: missing-git-directory\n")
        elif state == "invalid-config":
            (sample / ".git/config").write_text("[invalid\n")
        elif state == "unreadable-record":
            old_record = sample / ".git/kendex/armed/bot-instructions/-record"
            old_record.mkdir(parents=True)
        before = snapshot(sample)
        result = invoke(sample, "setup-retire")
        assert result.returncode == status, (state, result)
        if status:
            assert "github-repository-settings: core-retire-failed=" in result.stderr, result
            assert snapshot(sample) == before, state
        else:
            current = (sample / "AGENTS.md").read_bytes()
            assert b"generated by" not in current, state
            assert current.split(b"## Code Review Rules")[0] == agents_bytes.split(b"## Code Review Rules")[0]
            assert current.split(b"## Other rules")[1] == agents_bytes.split(b"## Other rules")[1]
            after = snapshot(sample)
            assert set(before) - set(after) == {".github/copilot-instructions.md",
                                               ".github/instructions/code-review.md",
                                               ".github/instructions/docs-architecture.instructions.md"}, state
            for path in set(before) & set(after) - {"AGENTS.md"}:
                assert before[path] == after[path], (state, path)


def core_cleanup(root):
    partial = fixture(root.name + "-partial")
    (partial / ".git/kendex/armed/github-repository-settings/-record").unlink()
    personal = partial / ".github/instructions/code-review.md"
    personal.parent.mkdir(parents=True)
    personal.write_bytes(b"Personal doctrine.\n")
    before_personal = personal.read_bytes()
    before_unrelated = (partial / "unrelated.bin").read_bytes()
    # The real renderer replaces copilot first, then refuses the unmanaged
    # doctrine. This is a reachable partial install, with no new arming.
    result = invoke(partial, "setup-install", setting="on")
    assert result.returncode == 2 and "bot-instructions: render=" in result.stderr, result
    produced = partial / ".github/copilot-instructions.md"
    assert produced.read_bytes().startswith(b"<!-- generated by bot-instructions"), result
    result = invoke(partial, "setup-retire", setting="invalid")
    assert result.returncode == 0, result
    assert not produced.exists()
    assert personal.read_bytes() == before_personal
    assert (partial / "unrelated.bin").read_bytes() == before_unrelated
    assert not (partial / ".git/kendex/armed/github-repository-settings/-record").exists()


def preserve_predecessor(root):
    rendered(root, "on")
    predecessor = root / "catalog/bot-instructions"
    install_predecessor(predecessor, renderer=True)
    for purpose, extra_env in (("unarmed sibling", {}), ("disabled sibling", {}),
                               ("host-located installation", {"KENDEX_BOT_INSTRUCTIONS_INSTALLED": "on"})):
        if purpose == "disabled sibling":
            (predecessor / "SKILL.md").rename(predecessor / "SKILL.md.disabled")
        if extra_env:
            predecessor = predecessor.rename(root / "separate-installation")
        before = snapshot(root)
        result = invoke(root, "setup-retire", extra_env=extra_env)
        assert result.returncode == 0, (purpose, result)
        assert result.stdout == "github-repository-settings: cleanup-preserved=bot-instructions\n", result
        assert snapshot(root) == before
    # An older engine has no evidence input for a different-harness install.
    (root / ".kendex-lock.json").write_text("{}\n")
    before = snapshot(root)
    result = invoke(root, "setup-retire")
    assert result.returncode == 2 and "Update kendex" in result.stderr and "Set up" in result.stderr, result
    assert snapshot(root) == before
    present = {"KENDEX_BOT_INSTRUCTIONS_INSTALLED": "on"}
    successor = launcher(root).parent.parent / "SKILL.md"
    for filename in ("SKILL.md", "SKILL.md.disabled"):
        if filename != successor.name:
            successor.rename(successor.with_name(filename))
        rendered(root, "off")
        assert f"github-repository-settings/{filename}#doctrine" in (root / "AGENTS.md").read_text()
        before = snapshot(root)
        result = invoke(root, "setup-retire", extra_env=present)
        assert result.returncode == 2 and "Use Set up on bot-instructions" in result.stderr, result
        assert "installed scripts/bot-instructions render" in result.stderr, result
        assert snapshot(root) == before
        result = invoke(root, "setup-retire", extra_env=dict(present, KENDEX_BOT_INSTRUCTIONS_RECOVERY="on"))
        assert result.returncode == 0 and snapshot(root) == before, result
    # Core runs one uninstaller even when its removal plan trashes copies
    # under multiple harnesses. Render from the parked Copilot copy.
    second = root / ".github/skills/github-repository-settings"
    shutil.copytree(successor.parent, second)
    result = subprocess.run([bash, str(second / "scripts/github-repository-settings"),
                             "setup-install", "--repo", str(root)], cwd=scratch,
                            env=dict(environment, GITHUB_STANDARD_BOT_REVIEW="off"),
                            capture_output=True, text=True)
    assert result.returncode == 0, result
    parked_pointer = ".github/skills/github-repository-settings/SKILL.md.disabled"
    assert f"{parked_pointer}#doctrine" in (root / "AGENTS.md").read_text()
    targets = [parked_pointer, ".github/skills/github-repository-settings"]
    plans = [dict(present, KENDEX_BOT_INSTRUCTIONS_REMOVED_PATHS=json.dumps(
        [successor.parent.relative_to(root).as_posix(), target])) for target in targets]
    before = snapshot(root)
    for plan in plans:
        result = invoke(root, "setup-retire", extra_env=plan)
        assert result.returncode == 2 and result.stderr.startswith("github-repository-settings: core-retire-failed="), result
        assert snapshot(root) == before
    redirected = subprocess.run([str(predecessor / "scripts/bot-instructions"), "render", "--repo", str(root),
                                 "--output", "local"], env=environment, capture_output=True, text=True)
    assert redirected.returncode == 0, redirected
    assert "separate-installation/SKILL.md.disabled#doctrine" in (root / "AGENTS.md").read_text()
    before = snapshot(root)
    for extra_env in (present, *plans):
        result = invoke(root, "setup-retire", extra_env=extra_env)
        assert result.returncode == 0 and snapshot(root) == before, result


class RecoveryFailed(AssertionError):
    pass


def lifecycle_engine():
    # The existing Linux suite owner supplies checkout kendex, and the released
    # package leg supplies its release. An explicit path binds this same fixture
    # to v1.21.0 for the recorded release-interface proof, without downloading.
    override = os.environ.get("GITHUB_REPOSITORY_SETTINGS_KENDEX", "")
    binary = override or shutil.which("kendex", path=environment.get("PATH"))
    if binary:
        binary = str(Path(binary).resolve())
        assert os.access(binary, os.X_OK), binary
        return binary
    policy = subprocess.run([bash, str(skills.parent / "tools/ci-job-set"),
                             "--suite-kendex", "macOS" if sys.platform == "darwin" else "Linux",
                             "skills/github-repository-settings/tests/github-repository-settings.test.sh"],
                            env=environment, capture_output=True, text=True)
    assert policy.returncode == 0 and policy.stdout.strip() == "none", policy
    print("not-run: core recovery fixture; suite policy supplies no kendex on this platform")
    return None


def lifecycle_catalog(root):
    catalog = root / "catalog/skills"
    root.mkdir(parents=True)
    for package in ("github-repository-settings", "review-gate"):
        shutil.copytree(skills / package, catalog / package,
                        ignore=shutil.ignore_patterns("tests", "__pycache__"))
    for package in ("reviewer", "harness-ci"):
        dependency = catalog / package
        dependency.mkdir()
        (dependency / "SKILL.md").write_text(
            f"---\nname: {package}\ndescription: Inert fixture dependency\n---\nFixture.\n")
    return catalog


def lifecycle_environment(home):
    return dict(environment, HOME=str(home), KENDEX_REAL_HOME=str(home),
                XDG_CONFIG_HOME=str(home / ".config"), XDG_STATE_HOME=str(home / ".local/state"),
                XDG_DATA_HOME=str(home / ".local/share"), XDG_CACHE_HOME=str(home / ".cache"),
                KENDEX_UI="plain", KENDEX_BACKGROUND_REFRESH="off", GIT_CONFIG_NOSYSTEM="1",
                GIT_CEILING_DIRECTORIES=str(home))


def released_retirement(binary):
    capability = subprocess.run([binary, "verify", "--help"], env=environment, cwd=scratch,
                                capture_output=True, text=True, check=True)
    if "--github-repository-settings-from" in capability.stdout:
        return False
    home = scratch / "released-retirement"
    root = home / "project"
    lifecycle_catalog(root)
    (root / "AGENTS.md").write_bytes(agents_bytes)
    (root / "kendex.toml").write_text('''schema = 7
[install]
harnesses = ["codex"]
method = "copy"
[sources.cat]
path = "catalog"
[bot-instructions]
schema = 1
[bot-instructions.repo]
name = "fixture"
summary = "Early release retirement fixture."
[bot-instructions.bots]
codex = true
''')
    env = lifecycle_environment(home)
    for cmd in (("init", "-q"), ("config", "gc.auto", "0"), ("config", "maintenance.auto", "false")):
        subprocess.run(["git", "-C", str(root), *cmd], env=env, check=True, capture_output=True)

    def cli(*args):
        return subprocess.run([binary, *args], cwd=root, env=env, capture_output=True, text=True)

    result = cli("add", "cat", "--skill", "github-repository-settings", "--yes", "--leave", "--throwaway")
    assert result.returncode == 0, result
    package = root / ".agents/skills/github-repository-settings"
    result = subprocess.run([bash, str(package / "scripts/bot-instructions"), "adopt", "--output", "local"], cwd=root,
                            env=env, capture_output=True, text=True)
    assert result.returncode == 1 and "agents-region:" in result.stderr, result
    result = subprocess.run([bash, str(package / "scripts/github-repository-settings"), "setup-install"], cwd=root,
                            env=dict(env, GITHUB_STANDARD_BOT_REVIEW="off"), capture_output=True, text=True)
    assert result.returncode == 0, result
    before = (root / "AGENTS.md").read_bytes()
    result = cli("remove", "--kind", "skill", "--leave", "--sweep", "github-repository-settings")
    assert result.returncode != 0 and "Update kendex" in result.stderr and "Set up" in result.stderr, result
    assert package.is_dir() and (root / "AGENTS.md").read_bytes() == before
    return True


def report_dependency(binary, name, copied=None, mutation=None):
    """Install review-gate and run its forwarder. With `copied`, Claude
    receives that one package as a copy in .claude/skills and the other as a
    link into .agents/skills, so each sibling lookup crosses a link."""
    home = scratch / name
    root = home / "project"
    catalog = lifecycle_catalog(root)
    if mutation:
        relative, original, replacement = mutation
        target = catalog / relative
        source = target.read_text()
        assert source.count(original) == 1, (relative, original)
        changed = source.replace(original, replacement)
        assert changed != source
        target.write_text(changed, newline="")
    if copied is None:
        delivery, harness = "agents", 'harnesses = ["codex"]\nmethod = "copy"'
    else:
        delivery, harness = "claude", 'harnesses = ["claude"]'
    (root / "kendex.toml").write_text(f'''schema = 7
[install]
{harness}
[sources.cat]
path = "catalog"
''' + (f'[skills.{copied}]\nsource = "cat"\nmethod = "copy"\n' if copied else ""))
    env = lifecycle_environment(home)
    for args in (("init", "-q"), ("config", "gc.auto", "0"),
                 ("config", "maintenance.auto", "false")):
        subprocess.run(["git", "-C", str(root), *args], env=env, check=True, capture_output=True)
    installed = subprocess.run([binary, "add", "cat", "--skill", "review-gate", "--yes", "--leave", "--throwaway"],
                               cwd=root, env=env, capture_output=True, text=True)
    assert installed.returncode == 0, installed
    skills_dir = root / f".{delivery}/skills"
    if copied is not None:
        linked = ({"review-gate", "github-repository-settings"} - {copied}).pop()
        assert (skills_dir / linked).is_symlink() and not (skills_dir / copied).is_symlink(), installed
        assert not (root / ".agents/skills" / copied).exists(), installed
    report = subprocess.run([bash, str(skills_dir / "review-gate/scripts/validate-standard.sh")], cwd=root,
                            env=dict(env, GITHUB_STANDARD_PLATFORM_CHECKS="false"),
                            capture_output=True, text=True)
    if mutation:
        return report
    assert report.returncode == 0, report
    assert report.stderr.count("review-gate-warning=deprecated-path ") == 1, report
    assert "note check=standard-platform-checks value=disabled" in report.stdout, report


def core_recovery(binary, name, break_cleanup=False):
    home = scratch / name
    root = home / "project"
    catalog = lifecycle_catalog(root)
    if break_cleanup:
        target = catalog / "github-repository-settings/scripts/github-repository-settings"
        source = target.read_text()
        original = 'if installed:'
        assert source.count(original) == 1
        changed = source.replace(original, 'if False and installed:')
        assert changed != source
        target.write_text(changed, newline="")
    # Record the actual old render exit, including core's recovery invocation.
    # The original renderer still executes; this is not a simulated transfer.
    legacy = catalog / "bot-instructions"
    install_predecessor(legacy, renderer=True)
    old = legacy / "scripts/bot-instructions"
    source = old.read_text()
    original = 'exec python3 -IB "$here/lib/main.py" "$@"'
    assert source.count(original) == 1
    changed = source.replace(original, '''status=0
python3 -IB "$here/lib/main.py" "$@" || status=$?
if [ "${1:-}" = render ]; then printf '%s\\n' "$status" > old-render.exit; fi
exit "$status"''')
    assert changed != source
    old.write_text(changed, newline="")
    (root / "kendex.toml").write_text('''schema = 7
[install]
harnesses = ["codex"]
method = "copy"
[sources.cat]
path = "catalog"
[bot-instructions]
schema = 1
[bot-instructions.repo]
name = "fixture"
summary = "Recovery fixture."
[bot-instructions.bots]
codex = true
copilot = true
coderabbit = false
qodo = false
qodo_best_practices = false
qodo_review_md = false
macroscope = false
''')
    (root / "AGENTS.md").write_bytes(agents_bytes)
    (root / "personal.bin").write_bytes(bytes(range(256)))
    env = lifecycle_environment(home)
    for args in (("init", "-q"), ("config", "gc.auto", "0"),
                 ("config", "maintenance.auto", "false")):
        subprocess.run(["git", "-C", str(root), *args], env=env, check=True, capture_output=True)
    adopted = subprocess.run([bash, str(old), "adopt", "--repo", str(root)],
                             env=env, capture_output=True, text=True)
    assert adopted.returncode == 1 and "agents-region:" in adopted.stderr, adopted

    def cli(*args):
        return subprocess.run([binary, *args], cwd=root, env=env, capture_output=True, text=True)

    version = cli("--version")
    assert version.returncode == 0, version
    print("recovery engine=" + version.stdout.strip())
    installed = cli("add", "cat", "--skill", "bot-instructions", "--yes", "--leave",
                    "--allow-repo-effects", "--throwaway")
    assert installed.returncode == 0, installed
    old_record = root / ".git/kendex/armed/bot-instructions/-record"
    new_record = root / ".git/kendex/armed/github-repository-settings/-record"
    assert old_record.is_file() and not new_record.exists()
    personal = root / ".github/instructions/personal.instructions.md"
    personal.write_bytes(b"Personal extension.\n")

    def review_files():
        result = {str(p.relative_to(root)): p.read_bytes()
                  for p in (root / ".github").rglob("*") if p.is_file()}
        result["AGENTS.md"] = (root / "AGENTS.md").read_bytes()
        assert ".github/copilot-instructions.md" in result
        return result

    canonical = review_files()
    # Deliberately marked edits are replaced by recovery's ordinary full render.
    copilot = root / ".github/copilot-instructions.md"
    copilot.write_bytes(copilot.read_bytes() + b"\nMarked personal edit.\n")
    agents = root / "AGENTS.md"
    before = agents.read_bytes()
    assert before.count(b"## Other rules") == 1
    agents.write_bytes(before.replace(b"## Other rules", b"Marked personal edit.\n\n## Other rules"))
    before_failure = review_files()
    # An invalid choice must refuse before any installer write, independently
    # of core's later recovery rendering. An absent one renders through the
    # standalone package installed beside this one.
    (root / "kendex.settings.toml").write_text('[env]\nGITHUB_STANDARD_BOT_REVIEW = "invalid"\n')
    refused = subprocess.run([bash, str(catalog / "github-repository-settings/scripts/github-repository-settings"),
                              "setup-install", "--repo", str(root)],
                             env=env, capture_output=True, text=True)
    assert refused.returncode == 2 and "setting=GITHUB_STANDARD_BOT_REVIEW" in refused.stderr, refused
    assert review_files() == before_failure
    (root / "old-render.exit").unlink()
    failed = cli("add", "cat", "--skill", "github-repository-settings", "--yes", "--leave",
                 "--allow-repo-effects", "--throwaway")
    assert failed.returncode != 0 and "setting=GITHUB_STANDARD_BOT_REVIEW" in failed.stderr, failed
    recovery_exit = (root / "old-render.exit").read_text()
    if recovery_exit != "0\n":
        raise RecoveryFailed(f"old recovery exit={recovery_exit!r}; {failed.stderr}")
    assert old_record.is_file() and not new_record.exists()
    assert review_files() == canonical
    assert (root / "personal.bin").read_bytes() == bytes(range(256))
    # Compare with an executing ordinary old full render on the same inputs.
    ordinary = subprocess.run([bash, str(root / ".agents/skills/bot-instructions/scripts/bot-instructions"),
                               "render", "--repo", str(root)], cwd=root, env=env, capture_output=True, text=True)
    assert ordinary.returncode == 0 and review_files() == canonical, ordinary


def renderer_parity():
    # The merged renderer duplicates the standalone package's, so the standalone
    # suites and its merge-queue check prove the shared files only while the
    # two stay equal. The standalone package's retirement (KEN-2362 proposal
    # c28ea5bc) removes the duplicate and this row.
    merged, legacy = skills / "github-repository-settings", skills / "bot-instructions"
    deltas = {
        "scripts/bot-instructions": "isolates the successor interpreter from project import paths",
        "scripts/lib/cli.py": "the wrapper's output-mode flag and clean successor diagnostic routing",
        "scripts/lib/errors.py": "the unset-mode refusal and plain successor compatibility records",
        "scripts/lib/run.py": "raises OutputModeRequired for a configured repository with no mode",
        "scripts/lib/repo_toml.py": "its trust note names the merged package's checker route",
        "scripts/lib/spec.py": "shares installed doctrine selection with standalone dispatch and retirement",
        "scripts/lib/tree.py": "reads staged nested-project paths",
        "scripts/lib/validators_repo.py": "checks whether retirement would leave a dangling doctrine pointer",
    }
    def renderer_files(package):
        names = {"scripts/bot-instructions"}
        names.update(str(path.relative_to(package)) for path in (package / "scripts/lib").glob("*.py")
                     if path.is_file())
        return names

    def section(path, heading):
        lines = path.read_text().splitlines(keepends=True)
        starts = [i for i, line in enumerate(lines) if line.rstrip("\n") == heading]
        assert len(starts) == 1, (path, heading, starts)
        body = []
        for line in lines[starts[0] + 1:]:
            if line.startswith(("# ", "## ")):
                break
            body.append(line)
        assert any(line.strip() for line in body), (path, heading)
        return "".join(body)

    def table(path, first):
        lines = path.read_text().splitlines(keepends=True)
        starts = [i for i, line in enumerate(lines) if line.startswith("|")
                  and line.strip().strip("|").split("|")[0].strip() == first]
        assert len(starts) == 1, (path, first, starts)
        rows = []
        for line in lines[starts[0]:]:
            if not line.strip():
                break
            rows.append(line)
        assert len(rows) > 2, (path, first)
        return "".join(rows)

    names, legacy_names = renderer_files(merged), renderer_files(legacy)
    assert names == legacy_names, names ^ legacy_names
    shared = legacy_names - set(deltas)
    assert set(deltas) <= legacy_names, set(deltas) - legacy_names
    assert {"scripts/lib/render.py", "scripts/lib/config.py"} <= shared
    unequal = sorted(name for name in shared
                     if (merged / name).read_bytes() != (legacy / name).read_bytes())
    assert not unequal, unequal
    for name, heading in (("SKILL.md", "## Doctrine"), ("SKILL.md", "## Default surfaces"),
                          ("schemas/renders.md", "## Doctrine routing")):
        assert section(merged / name, heading) == section(legacy / name, heading), (name, heading)
    for first in ("Input string", "Verb"):
        schema = "schemas/repo-toml.md"
        assert table(merged / schema, first) == table(legacy / schema, first), (schema, first)


contracts = {"arming-states": arming_states,
             "automatic-render": automatic_render, "region-bounds": region_bounds,
             "core-cleanup": core_cleanup, "write-boundary": write_boundary, "retirement": retirement, "preview": preview, "symlink": symlink, "selection": selection,
             "equality": equality, "checking": checking, "adoption": adoption,
             "declared-check": declared_check, "trusted-check": trusted_check,
             "explicit-full-check": explicit_full_check, "isolated-imports": isolated_imports,
             "preserve-predecessor": preserve_predecessor,
             "staged": staged, "settings": settings, "unconfigured": unconfigured, "standalone": standalone}
completed = 0
renderer_parity()
completed += 1
print("pass: renderer-parity")
for name, contract in contracts.items():
    contract(fixture(name))
    completed += 1
    print(f"pass: {name}")

root = fixture("linked-installation")
store = scratch / "package-store"
shutil.move(str(root / "catalog"), store)
(root / "catalog").mkdir()
for package in ("github-repository-settings", "review-gate"):
    (root / "catalog" / package).symlink_to(store / package, target_is_directory=True)
    assert (root / "catalog" / package).is_symlink()
selection(root)
completed += 1
print("pass: linked installation")

# One control proves the contracts go red: a preview that writes.
old, new = '    if dry_run:\n        return True', '    if False:\n        return True'
root = fixture("control-preview-write")
target = root / "catalog" / "github-repository-settings/scripts/lib/writer.py"
assert not target.is_symlink()
text = target.read_text()
assert text.count(old) == 1, old
changed = text.replace(old, new)
assert changed != text
# Git Bash must reach the mutant, not fail on rewritten CRLF script lines.
target.write_text(changed, newline="")
try:
    preview(root)
except AssertionError:
    completed += 1
    print("control rejected: preview-write")
else:
    raise AssertionError("control survived: preview-write")

# The ordinary-write guard must reject a checkout where core recorded nothing.
root = fixture("control-unarmed-write")
target = launcher(root)
text = target.read_text()
old = 'effects armed "$PWD" "$script_dir"'
assert text.count(old) == 1
changed = text.replace(old, 'true')
assert changed != text
target.write_text(changed, newline="")
try:
    write_boundary(root)
except AssertionError:
    completed += 1
    print("control rejected: unarmed-write")
else:
    raise AssertionError("control survived: unarmed-write")

# Prove the plain-project removal row detects loss of absence handling.
root = fixture("control-absent-repository")
target = launcher(root)
text = target.read_text()
old = '            return False\n        raise OSError(f"probe repository'
assert text.count(old) == 1
changed = text.replace(old, '            raise OSError("absence control")\n        raise OSError(f"probe repository')
assert changed != text
target.write_text(changed, newline="")
# arming_states creates its own installation from the package source. Point
# its fixture source at this disposable catalog so the mutation is exercised.
original_skills = skills
skills = root / "catalog"
try:
    arming_states(root, (("plain", 0),))
except AssertionError:
    completed += 1
    print("control rejected: absent-repository")
else:
    raise AssertionError("control survived: absent-repository")
finally:
    skills = original_skills

binary = lifecycle_engine()
if binary is not None:
    if released_retirement(binary):
        completed += 1
        print("pass: released engine refuses removal with package and effects intact")
    # Each control's red result is the refusal's stable diagnostic key. A
    # physical `cd -P` restores lookup through the link's target directory.
    for name, copied, mutation, key in (
        ("report-dependency", None,
         ("review-gate/SKILL.md", "required: [harness-ci, github-repository-settings]",
          "required: [harness-ci]"), "standard-report-load"),
        ("linked-forwarder", "github-repository-settings",
         ("review-gate/scripts/validate-standard.sh",
          'cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."',
          'cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."'), "standard-report-load"),
    ):
        report_dependency(binary, name, copied)
        completed += 1
        print(f"pass: review-gate reaches the report: {name}")
        unresolved = report_dependency(binary, "control-" + name, copied, mutation)
        if unresolved.returncode == 2 and f"review-gate-error={key}" in unresolved.stderr:
            completed += 1
            print(f"control rejected: {name}")
        else:
            raise AssertionError(f"control survived: {name} {unresolved}")
    report_dependency(binary, "linked-report", "review-gate")
    completed += 1
    print("pass: linked report loads its own libraries")
    core_recovery(binary, "core-recovery")
    completed += 1
    print("pass: core recovery preserves the armed predecessor")
    try:
        core_recovery(binary, "control-core-recovery", break_cleanup=True)
    except RecoveryFailed:
        completed += 1
        print("control rejected: cleanup removed old armed region")
    else:
        raise AssertionError("control survived: cleanup removed old armed region")

# skills/orch/tests/run-all.sh reads this numeric suite summary.
print(f"{completed} passed, 0 failed")
PY
