"""Exercise encrypted signing, RPC admission and checkpoint catch-up on loopback."""
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/debug"


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def wait_until(predicate):
    for _ in range(300):
        try:
            if predicate():
                return
        except OSError:
            pass
        time.sleep(.2)
    raise TimeoutError("node did not reach expected state")


with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    password = (secrets.token_hex(20) + "\n").encode()
    tokens = [secrets.token_hex(24) for _ in range(2)]
    urls = [f"http://127.0.0.1:{port()}" for _ in range(2)]
    p2p = [port(), port()]
    folders = [work / str(i) for i in range(2)]
    keys = [work / f"{i}.ycwallet" for i in range(2)]

    def wallet(i, op, *args):
        return subprocess.check_output(
            [BIN / "yourcoin-wallet", op, keys[i], *args],
            input=password, cwd=work, timeout=90
        ).strip()

    a, b = [wallet(i, "new").decode() for i in range(2)]
    vrf = wallet(0, "vrf-public").decode()
    for i, folder in enumerate(folders):
        folder.mkdir()
        (folder / "kzg_params.bin").symlink_to(ROOT / "kzg_params.bin")
        boot = [] if not i else [f"/ip4/127.0.0.1/tcp/{p2p[0]}"]
        (folder / "config.toml").write_text(f"""
initial_balances = [["{'0'*96}",10000],["{a}",100],["{b}",100]]
initial_stakes = [[1,20]]
validator_vrf_keys = ["{vrf}"]
block_time_secs = 1
boot_nodes = {json.dumps(boot)}
rpc_api_key = "{tokens[i]}"
rpc_port = {urls[i].split(':')[-1]}
metrics_port = {port()}
p2p_port = {p2p[i]}
archive_listen = "/ip4/127.0.0.1/tcp/0"
""")
    cfg = folders[0] / "config.toml"
    votes = [wallet(i, "vote", cfg, str(i+1), "0", "admit_validator 2") for i in range(2)]
    bond = wallet(1, "bond", cfg, "2", "0", "20")

    def rpc(i, path, data=None):
        req = urllib.request.Request(urls[i] + path, data=data, headers={"x-api-key": tokens[i]})
        with urllib.request.urlopen(req, timeout=5) as resp:
            return resp.read() if data else json.load(resp)

    def start(i):
        node = subprocess.Popen([BIN / "your_coin_bin", "--validator-wallet", keys[i]],
                                cwd=folders[i], stdin=subprocess.PIPE)
        node.stdin.write(password)
        node.stdin.close()
        return node

    def stop(node):
        if node.poll() is None:
            node.send_signal(signal.SIGINT)
            node.wait(timeout=15)

    first = start(0)
    try:
        wait_until(lambda: rpc(0, "/status"))
        for vote in votes:
            rpc(0, "/governance", vote)
        wait_until(lambda: 2 in rpc(0, "/validators")["registry"]["admitted"])
    finally:
        stop(first)
    path = work / "tip.bin"
    checkpoint = BIN / "checkpoint"
    pin = subprocess.check_output([checkpoint, "export", "config.toml", path],
                                  cwd=folders[0]).decode().strip()
    # Both databases are offline. Verify the certificate on each export.
    mirror_cfg = folders[0] / "mirror.toml"
    mirror_cfg.write_text(cfg.read_text() + '\ndata_dir = "data/backup-v5"\n')
    mirror_path = work / "mirror.bin"
    mirror_pin = subprocess.check_output(
        [checkpoint, "export", mirror_cfg, mirror_path], cwd=folders[0]
    ).decode().strip()
    assert mirror_pin == pin
    assert mirror_path.read_bytes() == path.read_bytes()
    subprocess.check_call([checkpoint, "import", "config.toml", path, pin], cwd=folders[1])
    nodes = []
    try:
        nodes.append(start(0))
        wait_until(lambda: rpc(0, "/status"))
        rpc(0, "/validator", bond)
        wait_until(lambda: rpc(0, "/validators")["stakes"][2] == 20)
        nodes.append(start(1))
        wait_until(lambda: rpc(1, "/validators")["stakes"][2] == 20)
        assert rpc(0, "/status") == rpc(1, "/status")
        subprocess.check_call([sys.executable, ROOT / "scripts/wan_soak.py", "--rounds", "3", *urls],
                              env={**os.environ, "YOURCOIN_TOKEN_0": tokens[0],
                                   "YOURCOIN_TOKEN_1": tokens[1]})
    finally:
        for node in nodes:
            stop(node)
