#!/usr/bin/env python3
"""End-to-end MCP smoke test of the headless DeckCraft binary (WHIQ fork).

Usage:
    cargo build --release -p deckcraft-cli
    python3 tests/mcp-contract/smoke.py [path/to/deckcraft-cli] [--keep]

Starts `deckcraft-cli mcp` confined to a scratch folder, speaks MCP over stdio and checks the
contract end to end: handshake, annotations, a deck made PowerPoint's way in one batch (slides on
layouts, a table, a chart, a picture marked up in percent of it, notes), a deck from a .potx, PNG / PDF /
outline export, a lossless in-place edit,
OLD_ renames, a job, a structured error and server_status. Prints one line per step and exits
non-zero on the first failure. Standard library only.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import queue
import time
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


class Mcp:
    def __init__(self, binary, folder, extra=()):
        args = [binary, "mcp", "--automation-read-root", folder, "--automation-write-root", folder, "--author", "WHIQ smoke"] + list(extra)
        self.err_path = os.path.join(folder, "server-stderr.txt")
        self.err = open(self.err_path, "w", encoding="utf-8")
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err, cwd=folder, text=True, encoding="utf-8")
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.next = 1
        init = self.request("initialize", {"protocolVersion": "2025-06-18"})
        assert init["result"]["serverInfo"]["name"] == "deckcraft", init
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
        self.p.stdin.flush()

    def _read(self):
        for line in self.p.stdout:
            line = line.strip()
            if line:
                self.q.put(json.loads(line))

    def request(self, method, params, timeout=120):
        i = self.next
        self.next += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        deadline = time.time() + timeout
        while True:
            v = self.q.get(timeout=max(0.1, deadline - time.time()))
            if v.get("id") == i:
                return v

    def call(self, tool, args=None):
        r = self.request("tools/call", {"name": tool, "arguments": args or {}})["result"]
        assert isinstance(r.get("structuredContent"), dict), ("structuredContent missing", tool, r)
        return r

    def ok(self, tool, args=None):
        r = self.call(tool, args)
        if r["isError"]:
            raise AssertionError(f"{tool} failed: {r['content'][0]['text']}")
        return r["structuredContent"]

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=60)
        self.err.close()
        return open(self.err_path, encoding="utf-8").read()


def step(name):
    print(f"ok  {name}", flush=True)


def make_png(m, folder, name):
    m.ok("new", {"theme": "Harbor"})
    path = os.path.join(folder, name)
    m.ok("render", {"path": path, "scale": 0.5})
    m.ok("close")
    return path


def main():
    binary = os.path.abspath(next((a for a in sys.argv[1:] if not a.startswith("--")), os.path.join(ROOT, "target", "release", "deckcraft-cli")))
    keep = "--keep" in sys.argv
    folder = tempfile.mkdtemp(prefix="deckcraft-smoke-")
    print(f"binary {binary}\nfolder {folder}")
    m = Mcp(binary, folder)
    try:
        tools = m.request("tools/list", {})["result"]["tools"]
        names = {t["name"] for t in tools}
        assert names == {"list_commands", "execute", "batch", "new", "open", "save", "close", "inspect", "export_markdown",
                         "render", "server_status", "job_status", "cancel", "render_preview", "evict"}, names
        ro = {t["name"] for t in tools if t["annotations"]["readOnlyHint"]}
        assert "save" not in ro and "inspect" in ro
        assert all(t["annotations"]["destructiveHint"] for t in tools if t["name"] in ("save", "execute"))
        step(f"handshake, {len(tools)} tools with annotations")

        photo = make_png(m, folder, "site-plan.png")
        # A deck made PowerPoint's way in one batch: new slides on layouts with the text in their own boxes, the inserts, notes.
        area = [60, 144, 840, 343]
        register = [["ID", "Item", "Owner"]] + [[f"R-{i:03}", f"Item {i}", "Site"] for i in range(12)]
        cmds = [
            {"command": "slide.new", "params": {"layout": "title", "title": "Site Logistics Review", "body": "Pilot week 3"}},
            {"command": "slide.new", "params": {"layout": "titleAndContent", "title": "Summary", "body": "Scope agreed\n\tPhase 2 next\nRisks tracked"}},
            {"command": "slide.notes", "params": {"text": "Open with the summary."}},
            {"command": "slide.new", "params": {"layout": "twoContent", "title": "Options", "body": "Option A\nCheaper"}},
            {"command": "slide.notes", "params": {"text": "Compare."}},
            {"command": "slide.new", "params": {"layout": "titleOnly", "title": "Register"}},
            {"command": "insert.table", "params": {"rows": len(register), "cols": 3, "data": register, "rect": area}},
            {"command": "slide.notes", "params": {"text": "The register."}},
            {"command": "slide.new", "params": {"layout": "sectionHeader", "title": "Part two"}},
            {"command": "slide.notes", "params": {"text": "Section break."}},
            {"command": "slide.new", "params": {"layout": "titleOnly", "title": "Monthly output"}},
            {"command": "insert.chart", "params": {"type": "bar", "categories": ["Jan", "Feb", "Mar"], "series": [{"name": "Plan", "values": [10, 20, 30]}, {"name": "Actual", "values": [8, 22, 27]}], "rect": area}},
            {"command": "slide.notes", "params": {"text": "Chart."}},
            {"command": "slide.new", "params": {"layout": "titleOnly", "title": "Site plan"}},
            {"command": "insert.picture", "params": {"path": "site-plan.png", "rect": [224, 144, 512, 288]}},
            {"command": "slide.notes", "params": {"text": "Mark-up."}},
        ]
        m.ok("new", {"theme": "Harbor", "blank": True})
        m.ok("batch", {"commands": cmds})
        doc = m.ok("inspect")
        image_slide = next(s["index"] for s in doc["slides"] if s.get("title") == "Site plan")
        pic = next(x for x in m.ok("inspect", {"slide": image_slide})["shapes"] if x.get("kind") == "picture")
        # the picture marked up the PowerPoint way: shapes over it, placed in percent of it (item 64: picture.overlay went)
        pid = pic["id"]
        m.ok("batch", {"commands": [
            {"command": "slide.go", "params": {"index": image_slide}},
            {"command": "shape.insert", "params": {"preset": "rect", "percentOf": pid, "rect": [10, 10, 25, 20], "text": "Storage"}},
            {"command": "shape.fill", "params": {"color": "#2B6CB0", "transparency": 0.65}},
            {"command": "shape.insert", "params": {"preset": "ellipse", "percentOf": pid, "rect": [55, 15, 30, 40], "text": "Crane radius"}},
            {"command": "shape.fill", "params": {"none": True}},
            {"command": "shape.line", "params": {"color": "#C53030", "dash": "dash"}},
            {"command": "shape.insert", "params": {"preset": "line", "percentOf": pid, "rect": [5, 60, 90, 30], "flip": "v"}},
            {"command": "shape.line", "params": {"color": "#2F855A", "width": 2, "head": "triangle", "tail": "triangle"}},
            {"command": "shape.freeform", "params": {"percentOf": pid, "points": [[5, 50], [20, 45], [35, 55], [50, 48]]}},
            {"command": "shape.line", "params": {"color": "#B7791F", "width": 2, "tail": "triangle"}},
            {"command": "shape.freeform", "params": {"percentOf": pid, "points": [[60, 70], [80, 65], [90, 85], [65, 90]], "closed": True}},
            {"command": "shape.fill", "params": {"color": "#6B46C1", "transparency": 0.65}},
            {"command": "insert.textBox", "params": {"percentOf": pid, "rect": [40, 92, 30, 6], "text": "Gate 1", "color": "#1A202C"}}]})
        m.ok("save", {"path": "review.pptx"})
        doc = m.ok("inspect")
        without_notes = [s["index"] for s in doc["slides"] if s["index"] > 0 and not s.get("notes")]
        assert not without_notes, without_notes
        step(f"a deck made PowerPoint's way in one batch: {len(doc['slides'])} slides, notes on every content slide")

        # Every zip is closed after reading: Windows refuses to rename a file another process holds open (the in-place save below
        # keeps the previous file as OLD_review.pptx).
        with zipfile.ZipFile(os.path.join(folder, "review.pptx")) as z:
            xml = "".join(z.read(n).decode("utf-8", "replace") for n in z.namelist() if n.startswith("ppt/slides/slide"))
        for needle in ['prstDash val="dash"', 'tailEnd type="triangle"', 'headEnd type="triangle"', "<a:custGeom>", "<c:chart", "<a:tbl>"]:
            assert needle in xml, needle
        step("mark-up: dashed, arrowed, freeform and filled shapes in the pptx")

        out = os.path.join(folder, "markup.png")
        m.ok("render", {"slide": image_slide, "path": out, "scale": 1})
        step(f"mark-up regression slide rendered to {out}")

        m.ok("save", {"path": "template.potx"})
        with zipfile.ZipFile(os.path.join(folder, "template.potx")) as zt:
            ct = zt.read("[Content_Types].xml").decode()
        assert "presentationml.template.main+xml" in ct, ct
        m.ok("open", {"path": "template.potx"})
        m.ok("execute", {"command": "slide.new", "params": {"layout": "titleAndContent", "title": "From the template", "body": "one"}})
        m.ok("save", {"path": "from-template.pptx"})
        with zipfile.ZipFile(os.path.join(folder, "from-template.pptx")) as zp:
            ct = zp.read("[Content_Types].xml").decode()
        assert "presentationml.presentation.main+xml" in ct and "template.main+xml" not in ct, ct
        step(".potx saved with the template content type; a deck made from it, saved as a presentation")

        m.ok("save", {"path": "slide.png", "scale": 0.5})
        m.ok("save", {"path": "deck.pdf"})
        m.ok("save", {"path": "outline.txt"})
        pdf = open(os.path.join(folder, "deck.pdf"), "rb").read()
        assert pdf[:4] == b"%PDF" and (b"/FontFile2" in pdf or b"/FontFile3" in pdf), "vector PDF with embedded fonts"
        if shutil.which("pdftotext"):
            txt = subprocess.run(["pdftotext", os.path.join(folder, "deck.pdf"), "-"], capture_output=True, text=True).stdout
            assert "From the template" in txt, txt
        assert "From the template" in open(os.path.join(folder, "outline.txt"), encoding="utf-8").read()
        step("export: PNG at scale 0.5, vector PDF with real text, outline")

        m.ok("open", {"path": "review.pptx"})
        sl = m.ok("inspect", {"slide": 1})
        title = next(s for s in sl["shapes"] if s.get("placeholder") in ("title", "ctrTitle") or s.get("name", "").startswith("Title"))
        m.ok("execute", {"command": "slide.go", "params": {"index": 1}})
        m.ok("execute", {"command": "text.set", "params": {"id": title["id"], "text": "Summary (edited)"}})
        r = m.ok("save", {})
        assert r.get("previous_files_renamed"), r
        with zipfile.ZipFile(os.path.join(folder, "OLD_review.pptx")) as zb, zipfile.ZipFile(os.path.join(folder, "review.pptx")) as za:
            before, after = set(zb.namelist()), set(za.namelist())
        assert before <= after, sorted(before - after)
        step("in-place edit kept every part; the previous file became OLD_review.pptx")

        r = m.ok("save", {"path": "all.png", "all": True, "scale": 0.2, "async": True})
        jid = r["job_id"]
        for _ in range(600):
            j = m.ok("job_status", {"job_id": jid})
            if j["status"] != "running":
                break
            time.sleep(0.1)
        assert j["status"] == "done", j
        assert j["progress"] == 1.0 and j["stages"] == ["rendering slides"], j
        step(f"job {jid}: {len(j['result']['files'])} PNGs, progress by stage ({j['steps']['done']}/{j['steps']['total']} slides)")

        e = m.call("execute", {"command": "slide.go", "params": {"index": 999}})
        err = e["structuredContent"]["error"]
        assert e["isError"] and err["code"] == "out_of_range" and err["next_step"], err
        st = m.ok("server_status")
        assert st["memory"]["measured"] and st["memory"]["rss_bytes"] > 0, st["memory"]
        assert "every_edits" in st["checkpoints"], st
        assert st["fonts"]["faces"] > 0 and st["fonts"]["arabic"], st["fonts"]
        assert m.ok("job_status")["jobs"], "job_status lists the export job"
        rc = m.ok("open", {"path": "review.pptx"})
        assert "would_drop" not in rc and "save_check" not in rc and rc["documents_touched"]["opened"], rc
        c = m.ok("cancel")
        assert c["cancelled"] is False and c["status"] == "not_running", c
        step("job_status lists the jobs, open says nothing would be dropped, cancel with nothing running")
        step(f"structured error `{err['code']}`; server_status: {st['memory']['rss_bytes'] // (1024 * 1024)} MB measured ({st['memory']['source'].split(':')[0]}), "
             f"{len(st['documents'])} documents, checkpoints every {st['checkpoints']['every_edits']} edits / {st['checkpoints']['every_secs']} s")
    finally:
        stderr = m.close()
        if not keep:
            shutil.rmtree(folder, ignore_errors=True)
        else:
            print(f"kept {folder}")
    if "panicked" in stderr:
        print(stderr)
        sys.exit(1)
    print("smoke test passed")


if __name__ == "__main__":
    main()
