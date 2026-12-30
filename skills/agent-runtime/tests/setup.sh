#!/usr/bin/env bash
# Inputs: skills/agent-runtime/**, skills/orch/**
set -euo pipefail
here="$(cd -- "${BASH_SOURCE[0]%/*}" && pwd -P)"
case "${1:-}" in
  --key-cache) shift; key_cache_only=true ;;
  '') key_cache_only=false ;;
  *) exec "$here/setup/setup.sh" "$@" ;;
esac

# A probe on PATH records digest invocations. Keyed fixture programs emit
# their own key, so selecting any other cached executable fails the row.
python3 -I -B - "$here/../.." "$@" <<'PY'
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from threading import Barrier

catalog = Path(sys.argv[1]).resolve()
source = Path(os.environ.get("RUNTIME_KEY_UNDER_TEST", catalog))
rows = ("unchanged", "built", "changed", "same-size-mtime", "added", "deleted", "moved",
        "replaced", "lost", "damaged", "truncated", "foreign", "writable", "simultaneous",
        "readonly-program-cache", "group-writable-parents", "symlink-memo",
        "readonly-memo-cache", "inaccessible-memo-cache", "unsafe-memo-folder",
        "unsafe-folder-with-memo", "no-home")
selected = sys.argv[2:] or rows
assert set(selected) <= set(rows), selected
env = os.environ.copy()
for variable in ("GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
    env.pop(variable, None)
bash = shutil.which("bash")
digest = shutil.which("sha256sum") or shutil.which("shasum")
stat = shutil.which("stat")
assert bash and digest and stat

with tempfile.TemporaryDirectory(prefix="runtime-key-") as scratch:
    case_root = Path(scratch).resolve()
    install = case_root / "installed skills [fixture] 'quoted'"
    for skill in ("agent-runtime", "orch"):
        shutil.copytree(source / skill, install / skill,
                        ignore=shutil.ignore_patterns("target", "__pycache__"), symlinks=True)
    lib = install / "agent-runtime/scripts/lib/key.sh"
    source_file = install / "agent-runtime/runtime/src/key-cache-fixture.rs"
    # Keep build and network tools off PATH. A wrong key must fail the row
    # without building or fetching a binary.
    tools = case_root / "bin"
    tools.mkdir()
    for name in ("awk", "bash", "cat", "find", "mkdir", "mktemp", "mv", "rm", "rmdir", "sort", "wc"):
        (tools / name).symlink_to(shutil.which(name))
    shim = tools / Path(digest).name
    shim.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >>"$DIGEST_TRACE"\n'
                    f'exec {shlex.quote(digest)} "$@"\n')
    shim.chmod(0o755)
    shim = tools / "stat"
    shim.write_text('#!/bin/sh\nprintf "%s\\n" stat >>"$STAT_TRACE"\n'
                    f'exec {shlex.quote(stat)} "$@"\n')
    shim.chmod(0o755)

    def key(runtime):
        return subprocess.check_output([bash, "-c", 'set -euo pipefail; '
            'refuse() { printf "%s\\n" "$*" >&2; exit 1; }; '
            '. "$1"; agent_runtime_key "$2"', "fixture", lib, runtime], env=env,
            text=True, timeout=15).strip()

    failures = []
    for row in selected:
        if os.geteuid() == 0 and row in ("readonly-program-cache", "readonly-memo-cache",
                                         "inaccessible-memo-cache"):
            print(f"skip: cached runtime key {row}: needs an unprivileged caller", flush=True)
            continue
        setup_original = None
        restore_permissions = []
        try:
            package = "agent-runtime" if row in ("unchanged", "built") else "orch"
            name = package if package == "agent-runtime" else "orch-runtime"
            wrapper = install / package / "scripts" / name
            runtime = install / package / "runtime"
            cache = case_root / row / "cache"
            binaries = cache / "bin"
            cache.parent.mkdir()
            if row != "built":
                binaries.mkdir(parents=True)
            trace = cache.parent / "digest"
            stat_trace = cache.parent / "stat"
            home = cache.parent / "home"
            xdg = home / ".cache"
            memo_root = xdg / "kendex" / "source-keys"
            home.mkdir()
            probe_env = dict(env, PATH=str(tools), AGENT_RUNTIME_CACHE=str(cache),
                             HOME=str(home), XDG_CACHE_HOME=str(xdg),
                             XDG_CONFIG_HOME=str(home / ".config"), XDG_DATA_HOME=str(home / ".data"),
                             XDG_STATE_HOME=str(home / ".state"),
                             DIGEST_TRACE=str(trace), STAT_TRACE=str(stat_trace))

            def place(value, folder=binaries):
                program = folder / f"{name}-{value}"
                program.write_text(f"#!/bin/sh\nprintf '%s\\n' {value}\n")
                program.chmod(0o755)
                return program

            def start():
                return subprocess.check_output([wrapper, "version"], env=probe_env,
                                               text=True, timeout=15).strip()

            source_file.write_text("// first\n")
            old_key = key(runtime)
            if row == "built":
                staged = place(old_key, cache.parent)
                setup = wrapper.with_name("setup")
                setup_original = setup.read_bytes()
                setup.write_text('#!/bin/sh\nset -eu\nmkdir -p "$AGENT_RUNTIME_CACHE/bin"\n'
                                 f'mv {shlex.quote(str(staged))} "$AGENT_RUNTIME_CACHE/bin/"\n')
                (tools / "cargo").symlink_to(shutil.which("false"))
            else:
                place(old_key)
            if row == "readonly-program-cache":
                for directory in (cache, binaries):
                    restore_permissions.append(directory)
                    directory.chmod(0o555)
                    assert not os.access(directory, os.W_OK), "fixture program cache is writable"
            elif row == "group-writable-parents":
                memo_root.parent.mkdir(parents=True)
                for directory in (cache.parent, home, xdg, memo_root.parent):
                    directory.chmod(0o775)
            elif row == "inaccessible-memo-cache":
                xdg.mkdir(mode=0o000)
                restore_permissions.append(xdg)
                assert not os.access(xdg, os.X_OK), "fixture user cache is searchable"
            elif row == "unsafe-memo-folder":
                memo_root.mkdir(parents=True, mode=0o775)
                memo_root.chmod(0o775)
            elif row == "no-home":
                probe_env.pop("HOME")
                probe_env.pop("XDG_CACHE_HOME")
            if row not in ("simultaneous", "inaccessible-memo-cache", "unsafe-memo-folder", "no-home"):
                assert start() == old_key, "cold start chose the wrong key"
                assert trace.stat().st_size, "cold start did not compute the full key"
                trace.unlink()

            if row == "changed":
                source_file.write_text("// changed length\n")
            elif row == "same-size-mtime":
                before = source_file.stat()
                source_file.write_text("// other\n")
                os.utime(source_file, ns=(before.st_atime_ns, before.st_mtime_ns))
                after = source_file.stat()
                assert (before.st_ino, before.st_size, before.st_mtime_ns) == (
                    after.st_ino, after.st_size, after.st_mtime_ns), "fixture changed identity, size or mtime"
            elif row == "added":
                source_file.with_suffix(".added").write_text("// new source\n")
            elif row == "deleted":
                source_file.unlink()
            elif row == "moved":
                source_file.rename(source_file.with_suffix(".moved"))
            elif row == "replaced":
                replacement = source_file.with_suffix(".replacement")
                replacement.write_text("// other\n")
                before = source_file.stat()
                os.utime(replacement, ns=(before.st_atime_ns, before.st_mtime_ns))
                assert replacement.stat().st_ino != before.st_ino
                replacement.replace(source_file)
            elif row in ("lost", "damaged", "truncated", "foreign", "writable",
                         "symlink-memo", "readonly-memo-cache", "unsafe-folder-with-memo"):
                memos = memo_root
                # Keep the source tree stable to distinguish an invalid memo
                # from an ordinary source change. Recover the damaged key
                # even when the new bytes are themselves valid hex digits.
                records = list(memos.rglob(".key"))
                assert len(records) == 1, "no single memo in the private source-keys folder"
                memo, = records
                if row == "lost":
                    memo.unlink()
                elif row == "damaged":
                    bad_key = "0" * 64
                    record = memo.read_bytes()
                    assert record.count(old_key.encode()) == 1
                    memo.write_bytes(record.replace(old_key.encode(), bad_key.encode()))
                    place(bad_key)
                elif row == "truncated":
                    record = memo.read_bytes()
                    assert record.endswith(b"\nend\n")
                    memo.write_bytes(record[:-4])
                elif row == "foreign":
                    foreign = case_root / "foreign skills"
                    foreign_install = Path(shutil.copytree(install, foreign, symlinks=True))
                    foreign_source = foreign_install / source_file.relative_to(install)
                    foreign_source.write_text("// foreign\n")
                    foreign_wrapper = foreign_install / wrapper.relative_to(install)
                    foreign_key = key(foreign_install / runtime.relative_to(install))
                    place(foreign_key)
                    assert subprocess.check_output([foreign_wrapper, "version"], env=probe_env,
                                                   text=True, timeout=15).strip() == foreign_key
                    foreign_memo, = (entry for entry in memos.rglob(".key") if entry != memo)
                    shutil.copyfile(foreign_memo, memo)
                    trace.unlink()
                elif row == "writable":
                    memo.chmod(0o666)
                elif row == "symlink-memo":
                    saved = memo.with_name(".saved")
                    memo.rename(saved)
                    memo.symlink_to(saved.name)
                elif row == "readonly-memo-cache":
                    memo_root.chmod(0o555)
                    restore_permissions.append(memo_root)
                    before = memo.stat()
                    assert not os.access(memo_root, os.W_OK), "fixture memo cache is writable"
                else:
                    memo_root.chmod(0o775)
                    before = memo.stat()

            expected = key(runtime)
            program_entries = set(cache.rglob("*"))
            if row in ("changed", "same-size-mtime", "added", "deleted", "moved", "replaced"):
                assert expected != old_key, "fixture did not change the full key"
                place(expected)
            if row == "simultaneous":
                ready = Barrier(2, timeout=15)

                def start_together():
                    ready.wait()
                    return start()

                with ThreadPoolExecutor(max_workers=2) as workers:
                    assert list(workers.map(lambda _: start_together(), range(2))) == [expected] * 2
                trace.unlink()

            stat_trace.unlink(missing_ok=True)
            assert start() == expected, "wrapper chose the wrong key"
            warm = row in ("unchanged", "built", "simultaneous", "readonly-program-cache",
                           "group-writable-parents")
            assert trace.exists() != warm, (
                "unexpected checksum" if trace.exists() else "no full key computation")
            if warm:
                stat_calls = 2 if sys.platform == "darwin" else 1
                assert stat_trace.read_text() == "stat\n" * stat_calls, (
                    f"warm start expected {stat_calls} stat calls")
                assert memo_root.stat().st_mode & 0o777 == 0o700, "memo folder is not private"
                memo, = memo_root.rglob(".key")
                assert memo.stat().st_mode & 0o777 == 0o600, "memo file is not private"
            elif row == "symlink-memo":
                assert memo.is_symlink(), "wrapper replaced a symlink memo"
            elif row == "readonly-memo-cache":
                assert memo.stat().st_ino == before.st_ino, "wrapper replaced a read-only memo"
            elif row == "inaccessible-memo-cache":
                xdg.chmod(0o700)
                assert not any(xdg.iterdir()), "wrapper populated the inaccessible cache"
            elif row == "unsafe-memo-folder":
                assert memo_root.stat().st_mode & 0o777 == 0o775 and not any(memo_root.iterdir()), (
                    "wrapper repaired or populated the unsafe memo folder")
            elif row == "unsafe-folder-with-memo":
                assert memo_root.stat().st_mode & 0o777 == 0o775 and memo.stat().st_ino == before.st_ino, (
                    "wrapper repaired the unsafe memo folder or replaced its memo")
            if row in ("inaccessible-memo-cache", "unsafe-memo-folder", "no-home"):
                assert set(cache.rglob("*")) == program_entries, "wrapper wrote into the program cache"
            print(f"pass: cached runtime key {row}", flush=True)
        except (AssertionError, OSError, ValueError, subprocess.SubprocessError) as error:
            print(f"fail: cached runtime key {row}: {error}", file=sys.stderr, flush=True)
            failures.append(row)
        finally:
            if setup_original is not None:
                setup.write_bytes(setup_original)
                (tools / "cargo").unlink(missing_ok=True)
            for directory in restore_permissions:
                directory.chmod(0o700)
            for suffix in (".rs", ".added", ".moved", ".replacement"):
                candidate = source_file.with_suffix(suffix)
                if candidate.exists():
                    candidate.unlink()
    sys.exit(bool(failures))
PY

if ! "$key_cache_only"; then exec "$here/setup/setup.sh"; fi
