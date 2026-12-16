import os, re, html, json

repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
docs_dir = os.path.join(repo_root, "docs")
ui_docs_dir = os.path.join(repo_root, "src", "ui", "docs")

chapters = [
    {"id": "readme", "file": "README.md", "title": "Overview & Architecture", "icon": "", "num": "00"},
    {"id": "01_introduction", "file": "01_introduction.md", "title": "1. Architecture & Networks", "icon": "", "num": "01"},
    {"id": "02_quickstart_desktop", "file": "02_quickstart_desktop.md", "title": "2. Desktop Quick Start", "icon": "", "num": "02"},
    {"id": "03_quickstart_android", "file": "03_quickstart_android.md", "title": "3. Android Mobile Setup", "icon": "", "num": "03"},
    {"id": "04_vault_and_security", "file": "04_vault_and_security.md", "title": "4. Vault & Key Security", "icon": "", "num": "04"},
    {"id": "05_atomic_swap_protocol", "file": "05_atomic_swap_protocol.md", "title": "5. Atomic Swap Protocol", "icon": "", "num": "05"},
    {"id": "06_tru_blockchain_engine", "file": "06_tru_blockchain_engine.md", "title": "6. TRU Blockchain Engine", "icon": "", "num": "06"},
    {"id": "07_base_layer2_engine", "file": "07_base_layer2_engine.md", "title": "7. Base L2 & Solana L1 Engines", "icon": "", "num": "07"},
    {"id": "08_p2p_orderbook_mesh", "file": "08_p2p_orderbook_mesh.md", "title": "8. P2P Orderbook Mesh", "icon": "", "num": "08"},
    {"id": "09_mobile_ndk_hardware", "file": "09_mobile_ndk_hardware.md", "title": "9. NDK Camera & Hardware", "icon": "", "num": "09"},
    {"id": "10_security_model_and_threat_analysis", "file": "10_security_model_and_threat_analysis.md", "title": "10. Security & Threat Model", "icon": "", "num": "10"},
    {"id": "11_troubleshooting_and_faq", "file": "11_troubleshooting_and_faq.md", "title": "11. Troubleshooting & FAQ", "icon": "", "num": "11"},
]

def format_inline(s):
    s = html.escape(s)
    code_spans = []
    def save_code(m):
        idx = len(code_spans)
        code_spans.append(f"<code>{m.group(1)}</code>")
        return f"\x00CODE{idx}\x00"
    s = re.sub(r"`([^`]+)`", save_code, s)
    s = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", s)
    s = re.sub(r"\*([^*]+)\*", r"<em>\1</em>", s)
    def link_repl(m):
        txt, target = m.group(1), m.group(2)
        if target.endswith(".md"):
            t_id = target[:-3]
            if t_id == "README":
                t_id = "readme"
            return f'<a href="#{t_id}" class="internal-link" data-doc-chapter="{t_id}">{txt}</a>'
        return f'<a href="{target}" target="_blank" rel="noopener noreferrer">{txt}</a>'
    s = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", link_repl, s)
    for idx, span in enumerate(code_spans):
        s = s.replace(f"\x00CODE{idx}\x00", span)
    return s

def md_to_html(text):
    lines = text.split("\n")
    out = []
    in_code = False
    code_lang = ""
    code_lines = []
    in_table = False
    table_rows = []
    in_list = False
    list_type = "ul"
    in_blockquote = False
    quote_lines = []

    def flush_list():
        nonlocal in_list
        if in_list:
            out.append(f"</{list_type}>")
            in_list = False

    def flush_table():
        nonlocal in_table, table_rows
        if in_table and table_rows:
            html_t = ["<div class=\"table-responsive\"><table class=\"doc-table\">"]
            header = table_rows[0]
            html_t.append("<thead><tr>")
            for cell in header:
                html_t.append(f"<th>{cell}</th>")
            html_t.append("</tr></thead>")
            if len(table_rows) > 1:
                html_t.append("<tbody>")
                for row in table_rows[1:]:
                    html_t.append("<tr>")
                    for cell in row:
                        html_t.append(f"<td>{cell}</td>")
                    html_t.append("</tr>")
                html_t.append("</tbody>")
            html_t.append("</table></div>")
            out.append("\n".join(html_t))
            in_table = False
            table_rows = []

    def flush_quote():
        nonlocal in_blockquote, quote_lines
        if in_blockquote:
            raw = "\n".join(quote_lines)
            alert_match = re.match(r"^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]\s*(.*)", raw, re.DOTALL)
            if alert_match:
                kind = alert_match.group(1).lower()
                body = alert_match.group(2).strip()
                out.append(f"<div class=\"doc-alert doc-alert-{kind}\"><div class=\"alert-title\">{kind.upper()}</div><div class=\"alert-body\">{format_inline(body)}</div></div>")
            else:
                out.append(f"<blockquote class=\"doc-quote\">{format_inline(raw)}</blockquote>")
            in_blockquote = False
            quote_lines = []

    for line in lines:
        stripped = line.strip()

        if not in_code and stripped.startswith("<") and not re.match(r"^<https?://", stripped) and not re.match(r"^<[a-zA-Z0-9_.+-]+@[a-zA-Z0-9-]+\.[a-zA-Z0-9-.]+>$", stripped):
            flush_list()
            flush_table()
            flush_quote()
            out.append(line)
            continue

        if stripped.startswith("```"):
            if in_code:
                code_text = "\n".join(code_lines)
                is_box_diagram = any(c in code_text for c in ["┌", "┐", "└", "┘", "├", "┤", "┬", "┴", "┼", "│"])
                code_content = html.escape(code_text)
                if is_box_diagram or code_lang.lower() == "diagram":
                    out.append(f"<div class=\"ascii-diagram-wrapper\"><div class=\"ascii-diagram-header\"><span class=\"ascii-diagram-tag\">SCHEMATIC DIAGRAM</span><span class=\"ascii-diagram-scroll-hint\">Scroll diagram</span></div><pre class=\"ascii-diagram-pre\"><code class=\"language-diagram\">{code_content}</code></pre></div>")
                else:
                    out.append(f"<div class=\"code-block-wrapper\"><div class=\"code-header\"><span class=\"code-lang\">{code_lang.upper()}</span><button type=\"button\" class=\"copy-btn\" data-doc-copy=\"1\" title=\"Copy code to clipboard\">Copy</button></div><pre><code class=\"language-{code_lang}\">{code_content}</code></pre></div>")
                in_code = False
                code_lines = []
                code_lang = ""
            else:
                flush_list()
                flush_table()
                flush_quote()
                in_code = True
                code_lang = stripped[3:].strip() or "text"
            continue

        if in_code:
            code_lines.append(line)
            continue

        if stripped.startswith(">"):
            flush_list()
            flush_table()
            in_blockquote = True
            quote_lines.append(stripped[1:].strip())
            continue
        elif in_blockquote:
            flush_quote()

        if "|" in line and (line.startswith("|") or stripped.endswith("|")):
            flush_list()
            raw_cells = re.split(r"(?<!\\)\|", line.strip().strip("|"))
            parts = [format_inline(c.strip().replace("\\|", "|")) for c in raw_cells]
            if parts and all(re.match(r"^:?-+:?$", p) for p in parts):
                continue
            in_table = True
            table_rows.append(parts)
            continue
        elif in_table:
            flush_table()

        if stripped.startswith("---") or stripped.startswith("***"):
            flush_list()
            out.append("<hr class=\"doc-divider\">")
            continue

        h_match = re.match(r"^(#{1,6})\s+(.*)$", stripped)
        if h_match:
            flush_list()
            level = len(h_match.group(1))
            htext = h_match.group(2)
            hid = re.sub(r"[^a-z0-9]+", "-", htext.lower()).strip("-")
            out.append(f"<h{level} id=\"{hid}\" class=\"doc-heading doc-h{level}\">{format_inline(htext)}<a class=\"anchor-link\" href=\"#{hid}\" title=\"Direct Link\">#</a></h{level}>")
            continue

        ul_match = re.match(r"^[-*]\s+(.*)$", stripped)
        if ul_match:
            if not in_list or list_type != "ul":
                flush_list()
                in_list = True
                list_type = "ul"
                out.append("<ul class=\"doc-list\">")
            out.append(f"<li>{format_inline(ul_match.group(1))}</li>")
            continue

        ol_match = re.match(r"^\d+\.\s+(.*)$", stripped)
        if ol_match:
            if not in_list or list_type != "ol":
                flush_list()
                in_list = True
                list_type = "ol"
                out.append("<ol class=\"doc-list\">")
            out.append(f"<li>{format_inline(ol_match.group(1))}</li>")
            continue

        if in_list:
            flush_list()

        if not stripped:
            continue

        out.append(f"<p class=\"doc-para\">{format_inline(stripped)}</p>")

    flush_list()
    flush_table()
    flush_quote()
    return "\n".join(out)

def main():
    chapters_data = []
    for ch in chapters:
        fpath = os.path.join(docs_dir, ch["file"])
        with open(fpath, "r", encoding="utf-8") as fp:
            raw = fp.read()
        plain_raw = html.unescape(re.sub(r"<[^>]+>", " ", raw))
        clean_text = re.sub(r"\s+", " ", re.sub(r"[#*_`|>-]", " ", plain_raw)).strip()
        word_count = len(clean_text.split())
        read_mins = max(1, round(word_count / 200))
        chapters_data.append({
            "id": ch["id"],
            "num": ch["num"],
            "file": ch["file"],
            "title": ch["title"],
            "icon": ch["icon"],
            "words": word_count,
            "read_time": f"{read_mins} min read",
            "html": md_to_html(raw),
            "raw_text": clean_text
        })

    chapters_json = json.dumps(chapters_data).replace("</", "<\\/")
    chapters_js_content = f"const CHAPTERS = {chapters_json};\n"

    ui_chapters_path = os.path.join(ui_docs_dir, "chapters_data.js")
    with open(ui_chapters_path, "w", encoding="utf-8") as fp:
        fp.write(chapters_js_content)

    docs_chapters_path = os.path.join(docs_dir, "js", "chapters.js")
    with open(docs_chapters_path, "w", encoding="utf-8") as fp:
        fp.write(chapters_js_content)

    print(f"Updated {ui_chapters_path} ({len(chapters_js_content)} bytes)")
    print(f"Updated {docs_chapters_path} ({len(chapters_js_content)} bytes)")

if __name__ == "__main__":
    main()
