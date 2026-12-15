"""Exercise a real isolated Rust node. The scalar 1 is public test data only."""
import argparse
import json
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import urllib.request

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
PUBLIC = "97f1d3a73197d7942695638c4fa9ac0fc3688c4f9774b905a14e3a3f171bac586c55e83ff97a1aeffb3af00adb22c6bb"
OTHER = "b3cae7b182916dfc1dd13cf501d3cbd13deaae737bd6ef0e2ffd06fcb0e7135cc8865387423a8ab610b272e8bfd2a969"


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


parser = argparse.ArgumentParser()
parser.add_argument("--validator", action="store_true")
validator = parser.parse_args().validator
binary = ROOT / "target/debug/your_coin_bin"

with tempfile.TemporaryDirectory() as tmp, sync_playwright() as pw:
    run = Path(tmp)
    for name in ["web", "kzg_params.bin"]:
        (run / name).symlink_to(ROOT / name)
    api = secrets.token_hex(24)
    rpc = port()
    url = f"http://127.0.0.1:{rpc}"
    extra = stake = ""
    if validator:
        # Another public fixture, independent of the sender and recipient.
        fixture = f"{42:064x}\n".encode()
        _, bls, _, vrf = subprocess.check_output(
            [binary, "--validator-public"], input=fixture, cwd=run
        ).decode().split()
        extra = f',["{bls}",100]'
        stake = f'initial_stakes = [[3,10]]\nvalidator_vrf_keys = ["{vrf}"]'
    (run / "config.toml").write_text(f"""
initial_balances = [["{'0'*96}",1000],["{PUBLIC}",100],["{OTHER}",10]{extra}]
{stake}
p2p_port = {port()}
rpc_api_key = "{api}"
block_time_secs = 1
min_fee = 2
rpc_port = {rpc}
metrics_port = {port()}
archive_listen = "/ip4/127.0.0.1/tcp/0"
""")
    if validator:
        node = subprocess.Popen([binary, "--validator-stdin"], cwd=run, stdin=subprocess.PIPE)
        node.stdin.write(fixture)
        node.stdin.close()
    else:
        node = subprocess.Popen([binary, "--headless"], cwd=run)
    try:
        for _ in range(100):
            try:
                with urllib.request.urlopen(url + "/wallet/", timeout=1):
                    break
            except OSError:
                assert node.poll() is None
                time.sleep(0.1)
        browser = pw.chromium.launch(executable_path=shutil.which("chromium"))
        page = browser.new_page(viewport={"width": 375, "height": 800})
        page.on("dialog", lambda d: d.accept())
        page.on("pageerror", lambda e: print(e))
        seen = []
        page.on("request", lambda r: seen.append(r.url + str(r.headers) + (r.post_data or "")))
        page.goto(url + "/wallet/")
        page.fill("#api", api)
        page.fill("#secret", f"{1:064x}")
        page.click("#connect")
        page.wait_for_selector("#send", timeout=8000)
        assert page.inner_text("#balance") == "100"
        page.fill("#amt", "7")
        page.click("#send")
        page.get_by_text("已确认", exact=False).wait_for(timeout=30000)
        assert page.inner_text("#balance") == "91"
        for i, balance, nonce in [(1, 91, 1), (2, 17, 0)]:
            req = urllib.request.Request(f"{url}/balance/{i}", headers={"x-api-key": api})
            with urllib.request.urlopen(req) as response:
                assert json.load(response) == {"balance": balance, "nonce": nonce}
        assert all(f"{1:064x}" not in r for r in seen)
        assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        page.click("#lock")
        assert not page.input_value("#secret") and not page.input_value("#api")
        page.fill("#api", api)
        page.fill("#secret", f"{53:064x}")
        page.click("#register")
        page.wait_for_selector("#send", timeout=30000)
        assert page.inner_text("#balance") == "0"
        assert page.inner_text("#owner") == f"账户 {4 if validator else 3}"
        assert all(f"{53:064x}" not in r for r in seen)
        browser.close()
        print("Node receipt and both account balances verified")
    finally:
        if node.poll() is None:
            node.send_signal(signal.SIGINT)
            node.wait(timeout=10)
