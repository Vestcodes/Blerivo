"""Copies each protocol page's "What it syncs" and "What it streams" lists into the protocols table and the website.

Run from the repository root: python3 -I scripts/sync_protocol_table.py .
"""

import pathlib
import re
import sys

repository = pathlib.Path(sys.argv[1])
protocol_pages = repository / "apps/docs/content/docs/protocols"
index_page = protocol_pages / "index.mdx"
platforms_file = repository / "apps/website/src/platforms.ts"


def read_bullets(page_text, heading):
    section = re.search(r"^## " + heading + r"\n(.*?)(?=^## |\Z)", page_text, re.M | re.S)
    if not section:
        return []
    return [line[2:].strip() for line in section.group(1).splitlines() if line.startswith("- ")]


def has_limits(page_text):
    limits = re.search(r"^## Limits\n(.*?)(?=^## |\Z)", page_text, re.M | re.S)
    return bool(limits and limits.group(1).strip() and "No platform limits" not in limits.group(1))


def format_string_array(readings):
    return "[" + ", ".join(f"'{reading}'" for reading in readings) + "]"


index_text = index_page.read_text()
platforms_text = platforms_file.read_text()
for name, slug in re.findall(r"^\| \[([^\]]+)\]\(/protocols/([a-z0-9-]+)\) \|", index_text, re.M):
    page_text = (protocol_pages / f"{slug}.mdx").read_text()
    syncs = read_bullets(page_text, "What it syncs")
    streams = read_bullets(page_text, "What it streams")
    limits_mark = "Yes" if has_limits(page_text) else ""
    table_row = f"| [{name}](/protocols/{slug}) | {', '.join(syncs)} | {', '.join(streams)} | {limits_mark} |"
    row_pattern = r"^\| \[" + re.escape(name) + r"\]\(/protocols/" + slug + r"\) \|[^\n]*$"
    index_text = re.sub(row_pattern, lambda _: table_row, index_text, count=1, flags=re.M)
    platform_pattern = re.compile(
        r"(name: '" + re.escape(name) + r"',\n(\s*)foundIn: [^\n]*\n\s*)"
        r"syncs: \[[^\]]*\],(\n\s*streams: \[[^\]]*\],)?"
    )
    platforms_text, replaced = platform_pattern.subn(
        lambda match: f"{match.group(1)}syncs: {format_string_array(syncs)},\n"
        f"{match.group(2)}streams: {format_string_array(streams)},",
        platforms_text,
    )
    if replaced != 1:
        sys.exit(f"{name} is not in {platforms_file}")
index_page.write_text(index_text)
platforms_file.write_text(platforms_text)
