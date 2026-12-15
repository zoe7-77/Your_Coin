"""Run after web/build.sh using Python Playwright and Chromium."""
import functools
import http.server
from pathlib import Path
import shutil
import threading

from playwright.sync_api import sync_playwright

handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=Path(__file__).parent)
with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server, sync_playwright() as pw:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
    try:
        page = browser.new_page(viewport={"width": 375, "height": 800})
        page.goto(f"http://127.0.0.1:{server.server_port}")
        page.wait_for_function("document.querySelector('#send').disabled === false")
        assert page.inner_text("#balance") == "25,000,000"
        for amount, balance in [("100", "24,999,900"), ("18446744073709551617", "24,999,900"), ("1", "24,999,899")]:
            page.fill("#amt", amount)
            page.click("#send")
            assert page.inner_text("#balance") == balance
        assert "25000101" in page.inner_text("#log")
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    finally:
        browser.close()
        server.shutdown()
