"""Read-only sampling of authorized YourCoin nodes, one request per node per second."""
import argparse
import concurrent.futures
import json
import math
import os
import re
import time
import urllib.parse
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def sample(url, token):
    req = urllib.request.Request(url + "/status", headers={"x-api-key": token})
    start = time.monotonic()
    with urllib.request.build_opener(NoRedirect).open(req, timeout=5) as response:
        data = json.loads(response.read(4096))
    for name in ("chain", "tip"):
        if not re.fullmatch("[0-9a-f]{64}", data[name]):
            raise ValueError("bad digest")
    if type(data["height"]) is not int or data["height"] < 0:
        raise ValueError("bad height")
    return data, (time.monotonic() - start) * 1000


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("urls", nargs="+")
    parser.add_argument("--rounds", type=int, default=60)
    parser.add_argument("--require-progress", action="store_true")
    args = parser.parse_args()
    if not 1 <= args.rounds <= 86400 or len(args.urls) > 16:
        parser.error("use 1–86400 rounds and at most 16 nodes")
    urls = [u.rstrip("/") for u in args.urls]
    if len(set(urls)) != len(urls):
        parser.error("duplicate node")
    tokens = []
    for i, url in enumerate(urls):
        p = urllib.parse.urlsplit(url)
        local = p.hostname in ("localhost", "127.0.0.1", "::1")
        if (not p.hostname or p.username is not None or p.query or p.fragment
                or p.path or (p.scheme != "https" and not (local and p.scheme == "http"))):
            parser.error("use HTTPS origins or local HTTP")
        tokens.append(os.environ[f"YOURCOIN_TOKEN_{i}"])
    history = {}
    chain = None
    errors = 0
    max_gap = 0
    samples = [[] for _ in urls]
    with concurrent.futures.ThreadPoolExecutor(max_workers=len(urls)) as pool:
        for n in range(args.rounds):
            futures = [pool.submit(sample, u, t) for u, t in zip(urls, tokens)]
            heights = []
            for i, future in enumerate(futures):
                try:
                    data, ms = future.result()
                except Exception as exc:
                    print(f"node {i} round {n} failed ({type(exc).__name__})")
                    errors += 1
                    continue
                chain = chain or data["chain"]
                h = data["height"]
                if chain != data["chain"] or history.setdefault(h, data["tip"]) != data["tip"]:
                    raise SystemExit(f"chain or tip mismatch at height {h}, node {i}")
                if samples[i] and h < samples[i][-1][0]:
                    raise SystemExit(f"height regression on node {i}")
                samples[i].append((h, ms))
                heights.append(h)
            if heights:
                max_gap = max(max_gap, max(heights) - min(heights))
            if n + 1 < args.rounds:
                time.sleep(1)
    for i, rows in enumerate(samples):
        if not rows:
            continue
        p95 = sorted(ms for _, ms in rows)[math.ceil(.95 * len(rows)) - 1]
        print(f"node {i} samples={len(rows)} p95_ms={p95:.1f} heights={rows[0][0]}..{rows[-1][0]}")
        if args.require_progress and rows[0][0] == rows[-1][0]:
            errors += 1
    print(f"max_height_gap={max_gap} errors={errors}")
    return int(errors > 0)


if __name__ == "__main__":
    raise SystemExit(main())
