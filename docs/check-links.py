"""Fail if a page in docs/book/ links to a local file or heading that does not exist."""
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parent / "book"


class Page(HTMLParser):
    def __init__(self, path):
        super().__init__()
        self.ids, self.links = set(), []
        self.feed(path.read_text(encoding="utf-8"))

    def handle_starttag(self, tag, attrs):
        if tag == "base":
            return
        for name, value in attrs:
            if name == "id":
                self.ids.add(value)
            elif name in ("href", "src") and value:
                self.links.append(value)


pages = {p: Page(p) for p in ROOT.rglob("*.html")}
bad = []
for path, page in pages.items():
    for link in page.links:
        url = urlsplit(link)
        if url.scheme or url.netloc:
            continue
        if url.path.startswith("/"):
            bad.append(f"{path.relative_to(ROOT)}: {link}: use a relative link, the site is not at /")
            continue
        target = (path.parent / unquote(url.path)).resolve() if url.path else path
        if target.is_dir():
            target /= "index.html"
        if not target.is_file():
            bad.append(f"{path.relative_to(ROOT)}: {link}: no such file")
        elif url.fragment and target in pages and unquote(url.fragment) not in pages[target].ids:
            bad.append(f"{path.relative_to(ROOT)}: {link}: no such heading")

print("\n".join(bad) or f"{len(pages)} pages, all local links work")
sys.exit(bool(bad))
