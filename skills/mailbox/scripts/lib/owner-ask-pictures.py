"""Owner question picture manifests and bounded reads for the two projections."""

import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys

# Slack shares up to ten files in one message. Linear Free accepts 10 MB.
MAX_PICTURES = 10
MAX_BYTES = 10_000_000
SIGNATURES = {".png": (b"\x89PNG\r\n\x1a\n",), ".jpg": (b"\xff\xd8\xff",),
              ".gif": (b"GIF87a", b"GIF89a"), ".webp": (b"RIFF",)}


class PictureError(ValueError):
    pass


def manifest(value):
    if not isinstance(value, list):
        raise PictureError("picture-list")
    if len(value) > MAX_PICTURES:
        raise PictureError("picture-count")
    for picture in value:
        if (not isinstance(picture, dict) or picture.keys() != {"path", "caption"}
                or not isinstance(picture["path"], str) or not Path(picture["path"]).name
                or re.search(r"[\x00-\x1f\x7f]", picture["path"])
                or not isinstance(picture["caption"], str) or "\0" in picture["caption"]):
            raise PictureError("picture-list")
    return value


def read_picture(path):
    path = Path(path)
    if not path.is_absolute() or ".." in path.parts or os.open not in os.supports_dir_fd or not hasattr(os, "O_NOFOLLOW"):
        raise PictureError("picture-unreadable")
    # Open each physical directory in turn. A new symlink in a parent or at
    # the file cannot redirect a pathname that lane-mail already confined.
    flags = os.O_NOFOLLOW | os.O_DIRECTORY
    directory = os.open(path.anchor, flags)
    try:
        for part in path.parts[1:-1]:
            child = os.open(part, flags, dir_fd=directory)
            os.close(directory)
            directory = child
        descriptor = os.open(path.name, os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
        with os.fdopen(descriptor, "rb") as source:
            info = os.fstat(source.fileno())
            if not stat.S_ISREG(info.st_mode):
                raise PictureError("picture-unreadable")
            if info.st_size > MAX_BYTES:
                raise PictureError("picture-size")
            data = source.read(MAX_BYTES + 1)
    finally:
        os.close(directory)
    if len(data) > MAX_BYTES:
        raise PictureError("picture-size")
    suffix = path.suffix.lower()
    if not any(data.startswith(signature) for signature in SIGNATURES.get(suffix, ())) or (
            suffix == ".webp" and data[8:12] != b"WEBP"):
        raise PictureError("picture-format")
    return data


def outbound_picture(picture, index, clean, allow_read=True):
    """Use the consumer's secret check for both outbound text and exact bytes."""
    name = Path(picture["path"]).name
    caption = picture["caption"]
    if not clean(name.encode()):
        return f"Picture {index}", "", None
    if not clean(caption.encode()) or not allow_read:
        return name, "", None
    try:
        data = read_picture(picture["path"])
    except (OSError, PictureError):
        return name, caption, None
    return name, caption, data if clean(data) else None


def secret_pattern(pattern_path):
    try:
        lines = Path(pattern_path).read_bytes().split(b"\n")
        pattern, = [line for line in lines if line.strip() and not line.lstrip().startswith(b"#")]
        return re.compile(pattern, re.I | re.M)
    except (OSError, ValueError, re.error) as error:
        raise PictureError("secret-pattern-invalid") from error


def check_question(pattern_path):
    request = json.load(sys.stdin)
    pictures = manifest(request["pictures"])
    regex = secret_pattern(pattern_path)
    if regex.search(request["question"].encode()):
        raise PictureError("secret-value")
    # Prepare safe names independently of the optional staging directory.
    clean = lambda value: not regex.search(value)
    unavailable = []
    for index, picture in enumerate(pictures, 1):
        name, _, _ = outbound_picture(picture, index, clean, False)
        unavailable.append(f"{name} is unavailable.")
    return unavailable


def stage(pattern_path, directory, lane_mail):
    """Stage checked bytes for Linear's existing path-based uploader."""
    pictures = manifest(json.load(sys.stdin))
    regex = secret_pattern(pattern_path)

    rows = []
    for index, picture in enumerate(pictures, 1):
        path = picture["path"]
        checked = subprocess.run([lane_mail, "attach-check", "--attach", path], stdout=subprocess.PIPE,
                                 stderr=subprocess.DEVNULL, text=True, check=False)
        confined = checked.returncode == 0 and checked.stdout == f"lane-mail: attach={path}\n"
        name, caption, data = outbound_picture(picture, index, lambda value: not regex.search(value), confined)
        row = {"index": index - 1, "name": name, "caption": caption}
        if data is not None:
            folder = Path(directory) / str(index)
            try:
                folder.mkdir(mode=0o700)
                staged = folder / name
                staged.write_bytes(data)
                row["staged"] = str(staged)
            except OSError:
                pass  # The question can still use this file's named placeholder.
        rows.append(row)
    return rows


def within_budget(seconds, command):
    # The optional worker and its curl/backoff children share a process group.
    # Keep its completed rows even when a later picture runs out of time.
    with subprocess.Popen(command, stdout=subprocess.PIPE, start_new_session=True) as worker:
        try:
            output, _ = worker.communicate(timeout=float(seconds))
        except subprocess.TimeoutExpired:
            try:
                os.killpg(worker.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            output, _ = worker.communicate()
            print("picture-phase-timeout", file=sys.stderr)
            sys.stdout.buffer.write(output)
            return 124
        sys.stdout.buffer.write(output)
        return worker.returncode


if __name__ == "__main__":
    action, *args = sys.argv[1:]
    try:
        if action == "manifest":
            with open(args[0], encoding="utf-8") as stream:
                print(json.dumps(manifest(json.load(stream)), ensure_ascii=True))
        elif action == "verify":
            read_picture(args[0])
        elif action == "check-question":
            print(json.dumps(check_question(*args), ensure_ascii=True))
        elif action == "stage":
            print(json.dumps(stage(*args), ensure_ascii=True))
        elif action == "within-budget":
            sys.exit(within_budget(args[0], args[1:]))
        else:
            sys.exit(2)
    except (OSError, UnicodeError, ValueError) as err:
        print(str(err) if isinstance(err, PictureError) else
              ("picture-unreadable" if action == "verify" else "picture-list"), file=sys.stderr)
        sys.exit(1)
