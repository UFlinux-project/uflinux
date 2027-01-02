#!/usr/bin/env python3
"""Structure-preserving .po merging, the way localization-gaps.md §30 describes it.

A row still in the template keeps its bytes and its comments.  A row the template
no longer lists is dropped rather than left as `#~` history.  A new row is appended
with the template's extracted comment and flags, and the translation written here.
"""
import re


def split_blocks(text):
    """(header, [entry blocks], trailing whitespace) of a .po file."""
    parts = text.split("\n\n")
    head = parts[0]
    body = parts[1:]
    tail = ""
    if body and not body[-1].strip():
        tail = body.pop()
    return head, body, tail


def join_blocks(head, body, tail=""):
    """Reassemble a file. gettext writes one blank line between blocks and a final newline."""
    out = "\n\n".join([head] + [b.rstrip("\n") for b in body] + ([tail] if tail else []))
    return out + "\n"


def _unquote(line):
    line = line.strip()
    if not (line.startswith('"') and line.endswith('"')):
        return ""
    body = line[1:-1]
    out = []
    i = 0
    while i < len(body):
        c = body[i]
        if c == "\\" and i + 1 < len(body):
            nxt = body[i + 1]
            out.append({"n": "\n", "t": "\t", "r": "\r", '"': '"', "\\": "\\"}.get(nxt, nxt))
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def block_id(block):
    """(msgctxt, msgid, msgid_plural) of a block, or None for a comment-only block."""
    ctx, msgid, plural, target = None, None, None, None
    for line in block.splitlines():
        if line.startswith("msgctxt "):
            target = "ctx"
        elif line.startswith("msgid_plural "):
            target = "plural"
        elif line.startswith("msgstr[") or line.startswith("msgstr "):
            target = "msgstr"
        elif line.startswith("msgid "):
            target = "msgid"
        elif line.startswith("#"):
            continue
        elif line.startswith('"'):
            pass
        else:
            continue
        value = _unquote(line.split(None, 1)[1] if not line.startswith('"') else line)
        if target == "ctx":
            ctx = (ctx or "") + value
        elif target == "msgid":
            msgid = (msgid or "") + value
        elif target == "plural":
            plural = (plural or "") + value
    if msgid is None:
        return None
    return (ctx or "", msgid, plural or "")


def _escape(text):
    return (text.replace("\\", "\\\\").replace('"', '\\"')
                .replace("\n", "\\n").replace("\t", "\\t").replace("\r", "\\r"))


def quoted_lines(text, width=78):
    """gettext's wrapping: break at spaces, never inside an escape sequence."""
    parts = re.split(r"(?<= )", text)
    lines, current = [], ""
    for part in parts:
        candidate = current + part
        if current and len(_escape(candidate)) + 2 > width:
            lines.append(current)
            current = part
        else:
            current = candidate
    if current:
        lines.append(current)
    if "\n" not in text and len(lines) == 1 and len(_escape(text)) + 2 <= width:
        return [f'"{_escape(text)}"']
    return [f'"{_escape(line)}"' for line in lines]


def msgstr_lines(keyword, text):
    lines = quoted_lines(text)
    if len(lines) == 1:
        return f"{keyword} {lines[0]}"
    return "\n".join([f"{keyword} \"\""] + lines)


def fill(block, translations):
    """Replace the msgstr of a template block with a translation (or a list of forms)."""
    lines = block.splitlines()
    cut = None
    for n, line in enumerate(lines):
        if line.startswith("msgstr") or line.startswith("#~"):
            cut = n
            break
    if cut is None:
        cut = len(lines)
    head = lines[:cut]
    if isinstance(translations, str):
        translations = [translations]
    plural = any(line.startswith("msgid_plural ") for line in lines)
    if plural and len(translations) == 1:
        translations = list(translations) * 2
    body = []
    if not plural and len(translations) == 1:
        body.append(msgstr_lines("msgstr", translations[0]))
    else:
        for i, text in enumerate(translations):
            body.append(msgstr_lines(f"msgstr[{i}]", text))
    return "\n".join(head + body)


def merge(text, template_blocks, template_index, translations):
    """Rewrite one catalogue: keep what the template still lists, append what it adds."""
    head, body, tail = split_blocks(text)
    kept, seen = [], set()
    for block in body:
        if block.lstrip().startswith("#~"):
            continue
        key = block_id(block)
        if key is None:
            continue
        if key not in template_index or key in seen:
            continue
        seen.add(key)
        kept.append(block)
    added = []
    for block in template_blocks:
        key = block_id(block)
        if key in seen:
            continue
        text = translations.get(key)
        if not text or (isinstance(text, list) and not all(text)):
            continue
        added.append(fill(block, text))
        seen.add(key)
    return join_blocks(head, kept + added, tail)


def template_blocks(text):
    _, body, _ = split_blocks(text)
    return [b for b in body if block_id(b)]
