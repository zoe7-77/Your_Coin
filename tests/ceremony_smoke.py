"""Exercise a two-party ceremony with disposable encrypted signing keys."""
from hashlib import sha256
from pathlib import Path
import secrets
import subprocess
import tempfile

BIN = Path(__file__).resolve().parents[1] / "target/debug"


def run(*args, password=None, reject=False):
    result = subprocess.run(args, input=password or b"", capture_output=True, timeout=90)
    if reject:
        assert result.returncode == 1, result.stderr
    else:
        result.check_returncode()
    return result.stdout


with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    public = work / "public"
    public.mkdir()
    passwords = [(secrets.token_hex(20) + "\n").encode() for _ in range(2)]
    keys = [work / f"{i}.ycwallet" for i in range(2)]
    names = [run(BIN / "yourcoin-wallet", "new", key, password=pw).strip()
             for key, pw in zip(keys, passwords)]
    roster = public / "roster.txt"
    roster.write_bytes(b"\n".join(names) + b"\n")
    initial = run(BIN / "gen_params", "8", public / "0.bin").decode().strip()
    pin = sha256(roster.read_bytes()).hexdigest()
    tool = BIN / "ceremony"
    for n in (1, 2):
        run(tool, "contribute", public / f"{n-1}.bin", public / f"{n}.bin", public / f"{n}.proof")
        attest = [tool, "attest", public, initial, pin, str(n)]
        if n == 1:
            run(*attest, keys[1], password=passwords[1], reject=True)
            assert not (public / "1.sig").exists()
        run(*attest, keys[n-1], password=passwords[n-1])
    audit = [tool, "audit", public, initial, pin]
    assert b"verified step 2" in run(*audit)
    run(tool, "audit", public, "0"*64, pin, reject=True)
    for suffix in ("sig", "proof", "bin"):
        target = public / f"2.{suffix}"
        original = target.read_bytes()
        target.write_bytes((public / f"1.{suffix}").read_bytes())
        run(*audit, reject=True)
        target.write_bytes(original)
    for order in (names[::-1], [names[0]] * 2, names[:1]):
        roster.write_bytes(b"\n".join(order) + b"\n")
        run(*audit, reject=True)
        run(tool, "audit", public, initial, sha256(roster.read_bytes()).hexdigest(), reject=True)
    print("Signed ceremony and tamper checks passed")
