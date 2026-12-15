"""Run after cargo build --locked. Only the driver talks to the test node."""
import hashlib
import json
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
WALLET = ROOT / "target/debug/yourcoin-wallet"
NODE = ROOT / "target/debug/your_coin_bin"


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    (work / "kzg_params.bin").symlink_to(ROOT / "kzg_params.bin")
    password = (secrets.token_hex(24) + "\n").encode()

    def sign(*args):
        return subprocess.check_output(
            [WALLET, *args], cwd=work, input=password, timeout=90
        ).decode().strip()

    payer = sign("new", "payer.ycwallet")
    payee = sign("new", "payee.ycwallet")
    rpc = port()
    api = secrets.token_hex(20)
    genesis = f"""
initial_balances = [["{'0'*96}",1000],["{payer}",100]]
min_fee = 2
block_time_secs = 1
"""
    (work / "genesis.toml").write_text(genesis)
    (work / "config.toml").write_text(genesis + f"""
rpc_api_key = "{api}"
rpc_port = {rpc}
metrics_port = {port()}
archive_listen = "/ip4/127.0.0.1/tcp/0"
""")
    registration = sign("register", "payee.ycwallet", "genesis.toml")

    def call(path, body=None):
        request = urllib.request.Request(
            f"http://127.0.0.1:{rpc}{path}",
            data=body and body.encode(),
            headers={"x-api-key": api, "content-type": "application/json"},
        )
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.read()

    node = subprocess.Popen([NODE, "--headless"], cwd=work)
    try:
        for _ in range(200):
            try:
                call("/wallet/state")
                break
            except OSError:
                assert node.poll() is None
                time.sleep(0.1)
        call("/register", registration)
        for _ in range(100):
            state = call("/wallet/state")
            if payee in json.loads(state)["accounts"]:
                break
            time.sleep(0.2)
        assert json.loads(state)["accounts"][2] == payee
        (work / "state.json").write_bytes(state)
        transfer = sign("sign", "payer.ycwallet", "genesis.toml", "state.json", payee, "11", "2")
        call("/transfer", transfer)
        txid = hashlib.sha256(bytes(json.loads(transfer)["sig"])).hexdigest()
        for _ in range(100):
            if json.loads(call("/receipt/" + txid))["height"] == 2:
                break
            time.sleep(0.2)
        assert json.loads(call("/receipt/" + txid))["height"] == 2
        assert json.loads(call("/balance/1")) == {"balance": 87, "nonce": 1}
        assert json.loads(call("/balance/2")) == {"balance": 11, "nonce": 0}
        print("Offline registration, payment, receipt and account states verified")
    finally:
        if node.poll() is None:
            node.send_signal(signal.SIGINT)
            node.wait(timeout=10)
