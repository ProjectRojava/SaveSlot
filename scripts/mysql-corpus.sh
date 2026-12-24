#!/usr/bin/env bash
# Fetches the MySQL and MariaDB test-suite `.test` files and writes the statement boundaries the
# suite itself reads, for `crates/saveslot-sql/tests/mysql_corpus.rs` (Phase 16f, ADR-084).
#
#   scripts/mysql-corpus.sh [DIR]            # default: target-corpus/ (git-ignored)
#   SAVESLOT_MYSQL_CORPUS=DIR cargo test -p saveslot-sql --test mysql_corpus -- --nocapture
#
# The files are GPL-2.0, so they are fetched, never committed: the repository holds this script,
# the pinned tags and the numbers measured from them (ADR-084). Each source is a sparse shallow
# clone of one directory, about 40 MB for both.
#
# Output: DIR/{mysql,mariadb}/statements.jsonl, one `{"file": "t/x.test", "start": N, "end": M}`
# per SQL statement, with byte offsets into the file. A statement is what mysqltest sends to the
# server: its own commands (`--echo`, `--error`, `let`, `if`, `while`, `source`, `eval`, …) and
# `#` comment lines are left out, and `DELIMITER`/`--delimiter` change where a statement ends.
set -euo pipefail

dest="${1:-target-corpus}"
mkdir -p "$dest"

MYSQL_URL=https://github.com/mysql/mysql-server.git
MYSQL_TAG=mysql-8.4.3
MYSQL_PATH=mysql-test/t
MARIADB_URL=https://github.com/MariaDB/server.git
MARIADB_TAG=mariadb-11.8.1
MARIADB_PATH=mysql-test/main

fetch() { # name url tag path
  local name=$1 url=$2 tag=$3 path=$4
  if [[ -d "$dest/$name/src/.git" ]]; then
    echo "skipping $name (already fetched)"
    return
  fi
  mkdir -p "$dest/$name"
  git clone --depth 1 --branch "$tag" --filter=blob:none --sparse "$url" "$dest/$name/src"
  git -C "$dest/$name/src" sparse-checkout set "$path"
}

fetch mysql "$MYSQL_URL" "$MYSQL_TAG" "$MYSQL_PATH"
fetch mariadb "$MARIADB_URL" "$MARIADB_TAG" "$MARIADB_PATH"

extract() { # test-directory output-directory
  python3 -I - "$1" "$2" <<'PY'
import json, os, sys

# mysqltest commands that are not SQL, matched on the first word of a statement (case-insensitive).
COMMANDS = {
    "let", "eval", "if", "while", "end", "source", "connect", "connection", "disconnect", "echo",
    "error", "delimiter", "sleep", "send", "reap", "exit", "inc", "dec", "dirty_close", "enable_warnings",
    "disable_warnings", "enable_query_log", "disable_query_log", "enable_result_log",
    "disable_result_log", "enable_abort_on_error", "disable_abort_on_error", "enable_ps_protocol",
    "disable_ps_protocol", "enable_metadata", "disable_metadata", "enable_info", "disable_info",
    "enable_session_track_info", "disable_session_track_info", "exec", "execw", "system",
    "perl", "save_master_pos", "sync_with_master", "sync_slave_with_master", "replace_result",
    "replace_regex", "replace_column", "replace_numeric_round", "sorted_result", "horizontal_results",
    "vertical_results", "query_vertical", "query_horizontal", "lowercase_result", "wait_for_slave_to_stop",
    "real_sleep", "remove_file", "write_file", "append_file", "cat_file", "copy_file", "move_file",
    "diff_files", "file_exists", "mkdir", "rmdir", "list_files", "result_format", "output", "die",
    "skip", "require", "disable_testcase", "enable_testcase", "start_timer", "end_timer", "sync_slave",
    "character_set", "ping", "reset_connection", "change_user", "send_eval", "assert", "expr",
    "shutdown_server", "send_quit", "enable_async_client", "disable_async_client", "enable_reconnect",
    "disable_reconnect", "wait_for_slave_to_start", "move_file", "force-rmdir", "cp", "mv",
    "enable_connect_log", "disable_connect_log", "disable_ps2_protocol", "enable_ps2_protocol",
    "disable_view_protocol", "enable_view_protocol", "disable_cursor_protocol", "enable_cursor_protocol",
    "disable_service_connection", "enable_service_connection", "disable_session_track_info",
    "enable_non_blocking_api", "disable_non_blocking_api", "disable_prepare_warnings",
    "enable_prepare_warnings", "disable_ps_protocol", "mysqltest", "begin_dump", "source_from",
}

def read_statements(text):
    """Yield (start, end) byte offsets of the SQL statements of one .test file."""
    data = text
    n = len(data)
    delim = b";"
    pos = 0
    out = []
    while pos < n:
        # Skip blank space between statements.
        while pos < n and data[pos:pos + 1] in b" \t\r\n":
            pos += 1
        if pos >= n:
            break
        line_end = data.find(b"\n", pos)
        if line_end < 0:
            line_end = n
        line = data[pos:line_end]
        stripped = line.lstrip()
        # `#` comment lines and `--` command lines run to the end of the line.
        if stripped.startswith(b"#"):
            pos = line_end + 1
            continue
        if stripped.startswith(b"--"):
            word = stripped[2:].split(None, 1)
            if word and word[0].lower() == b"delimiter" and len(word) > 1:
                arg = word[1].strip().rstrip(b";") or b";"
                delim = arg if arg else b";"
            pos = line_end + 1
            continue
        # Braces of `if`/`while` blocks sit on lines of their own.
        if stripped.startswith(b"}") or stripped.startswith(b"{"):
            pos = pos + (len(line) - len(stripped)) + 1
            continue
        head = stripped.split(None, 1)[0].lower().split(b"(")[0] if stripped else b""
        if head in (b"if", b"while"):
            brace = data.find(b"{", pos)
            pos = n if brace < 0 else brace + 1
            continue
        # A statement: read to the delimiter outside quotes and comments.
        i = pos
        quote = None
        while i < n:
            c = data[i:i + 1]
            if quote:
                if c == b"\\" and quote != b"`":
                    i += 2
                    continue
                if c == quote:
                    quote = None
                i += 1
                continue
            if c in (b"'", b'"', b"`"):
                quote = c
                i += 1
                continue
            if c == b"/" and data[i:i + 2] == b"/*":
                close = data.find(b"*/", i + 2)
                i = n if close < 0 else close + 2
                continue
            if data[i:i + len(delim)] == delim:
                break
            i += 1
        end = min(i, n)
        text_stmt = data[pos:end]
        first = text_stmt.lstrip().split(None, 1)
        word = first[0].decode("latin-1").lower() if first else ""
        word = word.split("(")[0].split(";")[0]
        ended_by = len(delim)
        if word == "delimiter":
            arg = text_stmt.strip().split(None, 1)
            delim = arg[1].strip() if len(arg) > 1 else b";"
        elif word and word not in COMMANDS and not word.startswith("{") and not word.startswith("}"):
            out.append((pos, end))
        pos = end + ended_by
    return out

def main(test_dir, out_dir):
    os.makedirs(out_dir, exist_ok=True)
    total = 0
    with open(os.path.join(out_dir, "statements.jsonl"), "w") as out:
        for name in sorted(os.listdir(test_dir)):
            if not name.endswith(".test"):
                continue
            path = os.path.join(test_dir, name)
            with open(path, "rb") as f:
                data = f.read()
            for start, end in read_statements(data):
                out.write(json.dumps({"file": os.path.relpath(path, out_dir), "start": start, "end": end}) + "\n")
                total += 1
    print(f"{out_dir}: {total} statements")

main(sys.argv[1], sys.argv[2])
PY
}

extract "$dest/mysql/src/$MYSQL_PATH" "$dest/mysql"
extract "$dest/mariadb/src/$MARIADB_PATH" "$dest/mariadb"
