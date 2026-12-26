"""Chooses the 50 planted faults of GATE 3 and the 15 of them that are held out.

freeze_faults.py <reach output> <fault list>

Uses only what `gate3.sh reach` counts, which never runs statesyn. A fault can
be chosen if it changes the bank hash of at least one public block and the
faulted client logged where, in every such block. Then, in turn, one fault of
each category (the text before the colon) until there are 50. Within a
category, and for the hold-out, the order is the SHA-256 of the name.
"""
import hashlib, sys

CHOSEN, HOLD_OUT = 50, 15


def order(text):
    return hashlib.sha256(text.encode()).hexdigest()


reach, fault_list = sys.argv[1:]
eligible = {}
for line in open(reach, encoding="utf-8"):
    cells = line.rstrip("\n").split("\t")
    if len(cells) == 6 and cells[0].isdigit():
        number, _, changed, unlogged, _, name = cells
        if int(changed) > 0 and int(unlogged) == 0:
            eligible.setdefault(name.split(":")[0], []).append((int(number), name))
queues = [sorted(eligible[c], key=lambda f: order(f[1])) for c in sorted(eligible)]
chosen = []
while len(chosen) < CHOSEN and any(queues):
    for queue in queues:
        if queue and len(chosen) < CHOSEN:
            chosen.append(queue.pop(0))
if len(chosen) < CHOSEN:
    sys.exit(f"only {len(chosen)} faults can be chosen")
held_out = set(sorted(chosen, key=lambda f: order("hold-out: " + f[1]))[:HOLD_OUT])
lines = [line.rstrip("\n").split("\t") for line in open(fault_list, encoding="utf-8")]
with open(fault_list, "w", encoding="utf-8", newline="\n") as out:
    for cells in lines:
        if not cells[0].startswith("#"):
            fault = (int(cells[0]), cells[2])
            cells[1] = "holdout" if fault in held_out else "open" if fault in chosen else "unused"
        out.write("\t".join(cells) + "\n")
print(f"{len(chosen)} chosen, {len(held_out)} of them held out")
