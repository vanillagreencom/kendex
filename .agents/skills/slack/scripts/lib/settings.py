"""Process settings and each root's presence and post identity settings.

Both use kendex's one settings reader. A root load starts from the caller's
original environment, not the launch checkout's loaded exports.
"""

from __future__ import annotations

import json
import os
import re
import shlex
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Mapping, Optional, Tuple
from urllib.parse import urlsplit

from refusals import Refusal, keyed

DEFAULT_API_URL = "https://slack.com/api"
DEFAULT_POLL_SECONDS = 15
DEFAULT_THREAD_DAYS = 7
DEFAULT_JARVIS_SESSION_MAX_AGE = 600
# The name `listen --status` shows for the presence SLACK_JARVIS_SESSION_FILE marks.
JARVIS_SESSION = "jarvis"
# Live fleets use SLACK_MASTER_FILE and SLACK_MASTER_MAX_AGE. Keep their
# aliases until kendex 2.0.0, the next major after the current 1.17.0 release.
PRESENCE_ALIASES = {
    "SLACK_JARVIS_SESSION_FILE": "SLACK_MASTER_FILE",
    "SLACK_JARVIS_SESSION_MAX_AGE": "SLACK_MASTER_MAX_AGE",
}
# The relay's re-exec keeps the same process, so it carries issued warnings
# through this internal transport and removes it from root settings reads.
RENAMED_SETTINGS = set(json.loads(os.environ.pop("_KENDEX_SLACK_RENAMED_SETTINGS", "[]")))
EMAIL = re.compile(r"^[^\s@,]+@[^\s@,]+$")
POST_ICON_EMOJI = re.compile(r":[a-zA-Z0-9_+-]+:")
# Direct library callers have no launcher snapshot. Do not pass the internal
# transport on to lane-mail or the root settings subprocess.
CALLER_ENV = (
    json.loads(os.environ.pop("_KENDEX_SLACK_CALLER_ENV"))
    if "_KENDEX_SLACK_CALLER_ENV" in os.environ else dict(os.environ)
)
CALLER_ENV.pop("_KENDEX_SLACK_RENAMED_SETTINGS", None)
# The reader runs in the root it reads: -I keeps that checkout's folder off
# its import path, so a root supplies settings values and never code.
ROOT_ENV = r'''
set -euo pipefail
source "$1/scripts/lib/kendex-env.sh"
kendex_project_env_supports selected-private-path || exit 1
kendex_load_project_env "$2" _slack_private_file -- "${@:4}" || exit 1
reader=$3
shift 3
export "$@"
exec "$reader" -I -c 'import json, os, sys; print(json.dumps(dict({name: os.environ[name] for name in sys.argv[2:] if name in os.environ}, private_file=sys.argv[1])))' "$_slack_private_file" "$@"
'''


@dataclass(frozen=True)
class Presence:
    """One root's hold file and freshness bound."""

    jarvis_session_file: str
    jarvis_session_max_age: int
    private_file: str = ".env.local"


@dataclass
class Settings:
    token: str
    app_token: str
    owners: List[str]
    poll_seconds: int
    thread_days: int
    api_url: str
    # The optional slash commands and Home tab: each command line runs with
    # no shell; empty is off. report_root is the checkout whose overseer
    # mailbox /report writes to, None for off.
    status_command: Tuple[str, ...] = ()
    asks_command: Tuple[str, ...] = ()
    home_command: Tuple[str, ...] = ()
    report_root: Optional[Path] = None
    inbound: str = "socket"
    deliver_seconds: int = 20

    def horizon(self, now: float) -> float:
        """SLACK_THREAD_DAYS before `now`: the one age every judge of age reads."""
        return now - self.thread_days * 86400


def _positive_int(name: str, default: int, env: Mapping[str, str] = os.environ, root: Optional[Path] = None) -> int:
    raw = env.get(name, "").strip()
    if raw == "":
        return default
    if not raw.isdigit() or int(raw) < 1:
        where = f" root={root}" if root is not None else ""
        raise Refusal("setting-invalid", f"{name}={raw}{where}")
    return int(raw)


def _command(name: str) -> Tuple[str, ...]:
    """A command line setting split as a shell splits words, run with no
    shell; unset or empty is off."""
    raw = os.environ.get(name, "").strip()
    try:
        return tuple(shlex.split(raw))
    except ValueError as err:
        raise Refusal("setting-invalid", f"{name}={raw}") from err


def _report_root() -> Optional[Path]:
    """SLACK_REPORT_ROOT as an absolute path, ~ expanded; whether it is a
    root the relay serves is the relay's to judge."""
    raw = os.environ.get("SLACK_REPORT_ROOT", "").strip()
    if raw == "":
        return None
    path = os.path.expanduser(raw)
    if not os.path.isabs(path):
        raise Refusal("setting-invalid", f"SLACK_REPORT_ROOT={raw}")
    return Path(path)


def owners_from_env() -> List[str]:
    raw = os.environ.get("SLACK_OWNERS", "").strip()
    if raw == "":
        raw = os.environ.get("KENDEX_USER_EMAIL", "").strip()
    owners = [part.strip() for part in raw.split(",") if part.strip()]
    for owner in owners:
        if not EMAIL.match(owner):
            raise Refusal("setting-invalid", f"SLACK_OWNERS={owner}")
    return owners


def user_handle() -> str:
    """The person whose overseer this is: KENDEX_USER_HANDLE, else the local
    part of KENDEX_USER_EMAIL. Never SLACK_OWNERS, which lists who is invited."""
    handle = os.environ.get("KENDEX_USER_HANDLE", "").strip()
    if handle:
        return handle
    email = os.environ.get("KENDEX_USER_EMAIL", "").strip()
    if email == "":
        raise Refusal("setting-missing", "KENDEX_USER_EMAIL")
    local = email.split("@", 1)[0]
    print(keyed("handle-from-email", local), file=sys.stderr, flush=True)
    return local


def _root_values(root: Path, *names: str) -> Dict[str, str]:
    orch = os.environ.get("SLACK_ORCH_DIR", "")
    if not orch:
        raise Refusal("orch-missing", str(root))
    try:
        proc = subprocess.run(
            ["bash", "-c", ROOT_ENV, "slack-root-settings", orch, str(root), sys.executable, *names],
            cwd=str(root), env=CALLER_ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            text=True, check=False,
        )
    except OSError as err:
        raise Refusal("setting-invalid", f"root={root} settings-reader={err}") from err
    if proc.returncode != 0:
        raise Refusal("setting-invalid", f"root={root} settings-reader={proc.stderr.strip()}")
    try:
        return json.loads(proc.stdout)
    except ValueError as err:
        raise Refusal("setting-invalid", f"root={root} settings-reader=invalid-output") from err


def load_presence(root: Path) -> Presence:
    """Read only the presence pair from this root, with caller precedence."""
    values = _root_values(root, *PRESENCE_ALIASES, *PRESENCE_ALIASES.values())
    for name, old in PRESENCE_ALIASES.items():
        if name not in values and old in values:
            values[name] = values[old]
            if old not in RENAMED_SETTINGS:
                print(f"setting-renamed old={old} new={name}", file=sys.stderr, flush=True)
                RENAMED_SETTINGS.add(old)
    path = os.path.expanduser(values.get("SLACK_JARVIS_SESSION_FILE", "").strip())
    if path and not os.path.isabs(path):
        path = str(root / path)
    return Presence(
        jarvis_session_file=path,
        jarvis_session_max_age=_positive_int("SLACK_JARVIS_SESSION_MAX_AGE", DEFAULT_JARVIS_SESSION_MAX_AGE, values, root),
        private_file=values["private_file"],
    )


def load_post_identity(root: Path) -> Dict[str, str]:
    # Jarvis carries only settings and refusals for presence reads.
    from secret import check as secret_check

    values = _root_values(root, "SLACK_POST_NAME", "SLACK_POST_ICON")
    fields = {}
    name = values.get("SLACK_POST_NAME", "").strip()
    if name:
        secret_check(name.encode(), "SLACK_POST_NAME")
        fields["username"] = name
    icon = values.get("SLACK_POST_ICON", "").strip()
    if not icon:
        return fields
    if POST_ICON_EMOJI.fullmatch(icon):
        fields["icon_emoji"] = icon
        return fields
    try:
        url = urlsplit(icon)
        # urlsplit accepts a nonnumeric port until it is read.
        port = url.port
        # RFC 9110 § 4.2.4 forbids userinfo in HTTPS URLs sent to another party.
        if (url.scheme == "https" and url.hostname and port != 0 and url.username is None
                and not re.search(r"[\s\x00-\x1f\x7f\\]", icon)):
            secret_check(icon.encode(), "SLACK_POST_ICON")
            fields["icon_url"] = icon
            return fields
    except ValueError:
        pass
    raise Refusal("setting-invalid", f"SLACK_POST_ICON root={root} fix=use an emoji shortcode or an HTTPS image URL")


def load(need_token: bool = True, need_owners: bool = True, need_app_token: bool = False) -> Settings:
    inbound = os.environ.get("SLACK_INBOUND", "").strip() or "socket"
    if inbound not in ("socket", "queue"):
        raise Refusal("setting-invalid", f"SLACK_INBOUND={inbound}")
    token = os.environ.get("SLACK_BOT_TOKEN", "").strip()
    app_token = os.environ.get("SLACK_APP_TOKEN", "").strip()
    owners = owners_from_env()
    missing = []
    if need_token and token == "":
        missing.append("SLACK_BOT_TOKEN")
    if need_app_token and inbound == "socket" and app_token == "":
        missing.append("SLACK_APP_TOKEN")
    if need_owners and not owners:
        missing.append("SLACK_OWNERS")
    if missing:
        raise Refusal(
            "setting-missing", missing[0], *[("setting-missing", m) for m in missing[1:]]
        )
    return Settings(
        token=token,
        app_token=app_token,
        owners=owners,
        poll_seconds=_positive_int("SLACK_POLL_SECONDS", DEFAULT_POLL_SECONDS),
        thread_days=_positive_int("SLACK_THREAD_DAYS", DEFAULT_THREAD_DAYS),
        api_url=os.environ.get("SLACK_API_URL", "").strip() or DEFAULT_API_URL,
        status_command=_command("SLACK_STATUS_COMMAND"),
        asks_command=_command("SLACK_ASKS_COMMAND"),
        home_command=_command("SLACK_HOME_COMMAND"),
        report_root=_report_root(),
        inbound=inbound,
        deliver_seconds=_positive_int("SLACK_DELIVER_SECONDS", 20),
    )
