# /// script
# dependencies = []
# ///
"""Linux CPU benchmark using the release server and a synthetic forecast."""
import hashlib
import json
import os
from pathlib import Path
import resource
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request

MODEL = ("https://huggingface.co/waseigo/elephant-1-decision-GGUF/resolve/"
         "6494b79c57cdac75edccf3661889975618175b3b/elephant-1-Q4_K_M.gguf")
CPU = ("https://github.com/ggml-org/llama.cpp/releases/download/b13537/"
       "llama-b13537-bin-ubuntu-x64.tar.gz")
CPU_SHA = "f752b930918c597e2acfa709d32a769e11de89a372df7272be70db99f5281fb6"
QUESTION = {"type": "choice", "instructions": "What weather does the forecast predict?",
            "criteria": {"sun": "Sunny and dry", "rain": "Rain or showers"}}
SUN = "The forecast predicts sunshine and dry weather."
RAIN = "Heavy rain and showers are forecast."

def fetch(url, path, digest):
    start = time.monotonic()
    subprocess.run(["wget", "-q", "--tries=3", "--timeout=60", "-O", path, url], check=True)
    with path.open("rb") as f:
        if hashlib.file_digest(f, "sha256").hexdigest() != digest:
            raise ValueError(f"checksum mismatch for {path.name}")
    print(path.name, "download and verify seconds", time.monotonic() - start)

def request(route, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + route, data, {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=300 if data else 3) as r:
        return json.load(r)

def start_server():
    global server, base
    if not model.exists():
        fetch(CPU, root / "cpu.tar.gz", CPU_SHA)
        subprocess.run(["tar", "-xzf", "cpu.tar.gz"], cwd=root, check=True)
        fetch(MODEL, model, os.environ["MODEL_SHA"])
        counts[0] += 1
    exe = next(root.rglob("llama-server"))
    with socket.socket() as sock:
        sock.bind(("localhost", 0))
        port = str(sock.getsockname()[1])
    base = "http://localhost:" + port
    started = time.monotonic()
    server = subprocess.Popen([exe, "-m", model, "-ngl", "0", "-t", "4", "-tb", "4",
                               "-c", "4096", "-b", "4096", "-ub", "4096", "-np", "1", "--port", port],
                              env=dict(os.environ, LD_LIBRARY_PATH=str(exe.parent)))
    while server.poll() is None and time.monotonic() - started < 240:
        try:
            if request("/health").get("status") == "ok":
                print("cold" if not counts[1] else "warm", "startup seconds", time.monotonic()-started)
                counts[1] += 1
                return
        except (urllib.error.URLError, TimeoutError):
            pass
        time.sleep(.2)
    raise RuntimeError("server failed to become ready")

def stop_server():
    global server
    if server is not None:
        server.terminate()
        try:
            server.wait(timeout=15)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait()
        server = None

def infer(state):
    if server is None:
        start_server()
    counts[2] += 1
    result = request("/v1/systemone", {"state": state, "questions": {"weather": QUESTION}})
    return result["answers"]["weather"]["choice"]

def replay(label, states, expected):
    before = counts.copy()
    for line, (state, answer, hit) in enumerate(states, 1):
        print(line, state, file=bridge.stdin, flush=True)
        reply = bridge.stdout.readline().strip()
        if reply == "infer":
            print(infer(state), file=bridge.stdin, flush=True)
            reply = bridge.stdout.readline().strip()
        verdict = "Pass" if answer == "sun" else "Violation"
        assert reply == f"{line} {verdict} {str(hit).lower()}", reply
    delta = [a-b for a,b in zip(counts,before)]
    print(label, "model downloads, starts, inference calls", delta)
    assert delta == expected

def measure():
    replay("cold", [(SUN,"sun",False),(RAIN,"rain",False)], [1,1,2])
    stop_server()
    replay("all hits", [(SUN,"sun",True),(RAIN,"rain",True)], [0,0,0])
    edit = "Tomorrow will be rainy with heavy showers."
    replay("edit", [(SUN,"sun",True),(edit,"rain",False)], [0,1,1])
    replay("prepend", [("Sunny and dry today.","sun",False),(SUN,"sun",True),
                       (edit,"rain",True)], [0,0,1])
    for size in (128,512,2048):
        def tokens(text):
            return request("/tokenize", {"content": text, "add_special": False})["tokens"]
        ids = tokens(" weather" * (size * 2) + SUN)
        state = request("/detokenize", {"tokens": ids[-size:]})["content"]
        assert len(tokens(state)) == size
        start = time.monotonic()
        answer = infer(state)
        print("state tokens", size, "seconds", time.monotonic()-start, "answer", answer)
        assert answer in QUESTION["criteria"]

def sample():
    global low
    while not done.wait(.1):
        low = min(low, shutil.disk_usage(root).free)

with tempfile.TemporaryDirectory() as folder:
    root = Path(folder)
    model = root / "model.gguf"
    server = None
    counts = [0,0,0]
    low = shutil.disk_usage(root).free
    done = threading.Event()
    sampler = threading.Thread(target=sample)
    print("CPU affinity", len(os.sched_getaffinity(0)), Path("/proc/meminfo").read_text().splitlines()[0])
    with subprocess.Popen(["target/release/examples/replay"], text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, env=dict(os.environ, QUESTION=json.dumps(QUESTION))) as bridge:
        sampler.start()
        try:
            measure()
        finally:
            bridge.stdin.close()
            stop_server()
            done.set()
            sampler.join()
            print("minimum sampled disk free bytes", low)
            print("peak child RSS KiB", resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
        assert bridge.wait() == 0
