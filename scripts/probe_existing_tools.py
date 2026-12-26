"""Probe: which planted differences does solcap-tools locate?
Synthetic captures only. Side 1 = Agave bank_hash_details JSON, side 2 = Firedancer solcap (pcapng).
Usage: probe_existing_tools.py <solcap-tools binary> <output dir, deleted and recreated>"""
import base64, hashlib, json, os, re, struct, subprocess, sys, time, copy, shutil
EXE, OUT = sys.argv[1], sys.argv[2]
A58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
def b58(b):
    n = int.from_bytes(b, "big"); s = ""
    while n: n, r = divmod(n, 58); s = A58[r] + s
    return "1" * (len(b) - len(b.lstrip(b"\0"))) + s
def h(*a): return hashlib.sha256(repr(a).encode()).digest()
SLOTS, ACCTS, FAULT_SLOT = 60, 40, 1037
def world():
    w = {}
    for s in range(1000, 1000 + SLOTS):
        w[s] = {h("k", s, i): dict(l=10**6 + s * i, o=h("o", i % 5), e=0, d=h("d", s, i) * (1 + i % 4), t=i) for i in range(ACCTS)}
    return w
def canon(a, k):  # what the lattice hash commits to
    return b"" if a["l"] == 0 else struct.pack("<Q", a["l"]) + a["d"] + bytes([a["e"]]) + a["o"] + k
def bank_hashes(w):
    st, out, prev = {}, {}, b"\0" * 32
    for s in sorted(w):
        st.update({k: canon(a, k) for k, a in w[s].items()})
        lt = hashlib.sha256(b"".join(k + c for k, c in sorted(st.items()) if c)).digest()
        out[s] = (hashlib.sha256(prev + lt).digest(), prev, lt); prev = out[s][0]
    return out
def write_json(w, d):
    os.makedirs(d); bh = bank_hashes(w)
    det = [dict(slot=s, bank_hash=b58(bh[s][0]), parent_bank_hash=b58(bh[s][1]), signature_count=7, last_blockhash=b58(h("p", s)),
        accounts_lt_hash_checksum=b58(bh[s][2]), accounts=[dict(pubkey=b58(k), owner=b58(a["o"]), lamports=a["l"], executable=bool(a["e"]),
        data=base64.b64encode(a["d"]).decode()) for k, a in sorted(w[s].items())]) for s in sorted(w)]
    json.dump(dict(version="t", account_data_encoding="base64", bank_hash_details=det), open(d + "/slots.json", "w"))
def write_solcap(w, f):
    bh = bank_hashes(w)
    with open(f, "wb") as o:
        o.write(struct.pack("<IIIHHqI", 0x0A0D0D0A, 28, 0x1A2B3C4D, 1, 0, -1, 28)); o.write(struct.pack("<IIHHII", 1, 20, 147, 0, 0, 20))
        def epb(t, s, x, p):
            p = struct.pack("<IIQ", t, s, x) + p; pad = -len(p) % 4; n = 28 + len(p) + pad + 4
            o.write(struct.pack("<IIIIIII", 6, n, 0, 0, 0, len(p), len(p)) + p + b"\0" * pad + struct.pack("<I", n))
        for s in sorted(w):
            for k, a in w[s].items():
                epb(1, s, a["t"], k + struct.pack("<Q", a["l"]) + a["o"] + bytes([a["e"], 0, 0, 0]) + struct.pack("<Q", len(a["d"])) + a["d"])
            epb(2, s, 0, bh[s][0] + bh[s][1] + bh[s][2] + h("p", s) + struct.pack("<Q", 7))
def fault(name):
    a, b = world(), world(); k = list(b[FAULT_SLOT])[11]; x = b[FAULT_SLOT][k]; field = None
    if name == "lamports": x["l"] += 1; field = "Lamports"
    elif name == "owner": x["o"] = h("bad"); field = "Owner"
    elif name == "executable": x["e"] = 1; field = "Executable"
    elif name == "data_same_len": x["d"] = bytes([x["d"][0] ^ 1]) + x["d"][1:]; field = "Data"
    elif name == "data_len": x["d"] += b"\0"; field = "Data Size"
    elif name == "missing_write": del b[FAULT_SLOT][k]; field = "only in Source 1"
    elif name == "extra_write": k = h("new"); b[FAULT_SLOT][k] = dict(x, l=5); field = "only in Source 2"
    elif name == "all_writes_missing": b[FAULT_SLOT] = {}; field = "only in Source 1"
    elif name == "slot_missing": del b[FAULT_SLOT]; field = "slot"
    elif name == "benign_zero_lamports": a[FAULT_SLOT][k].update(l=0, d=b""); x["l"] = 0
    elif name == "benign_noop_rewrite":
        pk, pa = next(iter(a[FAULT_SLOT - 1].items())); a[FAULT_SLOT][pk] = dict(pa); k = pk
    return a, b, k, field
NAMES = ["identical", "lamports", "owner", "executable", "data_same_len", "data_len", "missing_write", "extra_write", "all_writes_missing", "slot_missing", "benign_zero_lamports", "benign_noop_rewrite"]
shutil.rmtree(OUT, ignore_errors=True); os.makedirs(OUT)
print(f"{'case':22} {'bank hash':9} {'flagged slots':14} first slot  account field  bytes(json/solcap)  time")
for n in NAMES:
    a, b, k, field = fault(n); d = f"{OUT}/{n}"; os.makedirs(d); write_json(a, d + "/agave"); write_solcap(b, d + "/fd.solcap")
    ha, hb = bank_hashes(a), bank_hashes(b)
    t = time.time(); r = subprocess.run([EXE, "diff", "-v", "5", d + "/agave", d + "/fd.solcap"], capture_output=True, text=True, encoding="utf-8", errors="replace"); t = time.time() - t
    txt = re.sub(r"\x1b\[[0-9;]*m", "", r.stdout); open(d + "/out.txt", "w", encoding="utf-8").write(txt + r.stderr)
    bad = [int(m) for m in re.findall(r"Slot (\d+) - MISMATCH", txt)]
    sec = re.split(r"\nSlot \d+ - ", txt.split(f"Slot {bad[0]} - MISMATCH", 1)[1])[0] if bad else ""
    same = all(ha[s][0] == hb[s][0] for s in ha if s in hb)
    print(f"{n:22} {'same' if same else 'differs':9} {len(bad):<14} {str(bad[0]) if bad else '-':11} {'yes' if b58(k) in sec else 'no':7} {'yes' if field and field in sec else '-' if not field else 'no':6} {os.path.getsize(d+'/agave/slots.json')}/{os.path.getsize(d+'/fd.solcap')}  {t:.2f}s exit={r.returncode}")
