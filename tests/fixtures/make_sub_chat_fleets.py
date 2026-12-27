"""Writes sub_chat_fleets.json: made-up lists of chats, and how their sub-chats have to stand on every app.

The desktop (sb-core's board), Android and the iPhone read the same file in their tests, so a rule that changes on one
of them only is found. This says the rules a second time, on its own: run it again only when a rule changes.

    python3 tests/fixtures/make_sub_chat_fleets.py

A chat is [computer, id, activity, seconds since it was used, parent or "", marks]. Marks: w warm, s starred, r sent by
another chat. "off" has the computers that don't answer. What has to come out:
  under   sub-chat: the chat it is drawn under
  lines   parent: its fold line
  stays   the parents whose tree stays on the list whatever is newer (the others are one plain idle row each)
"""
import json
import pathlib

SEED = 943
FLEETS = 160


class Rolls:
    """The generator of the iPhone's own tests (SubChatsTests.swift, Seeded)."""

    def __init__(self, seed):
        self.state = seed

    def next(self, n):
        self.state = (self.state * 6364136223846793005 + 1442695040888963407) % 2**64
        return ((self.state ^ (self.state >> 29)) >> 16) % n

    def pick(self, items):
        return items[self.next(len(items))]


def fleet(g):
    # Half of them are calm: many quiet chats, so that there are trees past the number an app keeps.
    calm = g.next(2)
    n = 24 + g.next(12) if calm else 1 + g.next(24)
    machines = [g.pick(["alpha", "beta"]) for _ in range(n)]
    out = []
    for i in range(n):
        activity = g.pick(["quiet"] * 5 + ["needs", "held", "parked", "working", "stalled"])
        plain = calm and g.next(12)
        activity = "quiet" if plain else activity
        ago = {"quiet": g.pick([5, 500, 5000, 90_000, 250_000]), "parked": 100_000}.get(activity, 60) + i
        parent = ""
        if g.next(2 if calm else 3):
            j = g.next(n + 1)
            parent = f"{machines[j] if j < n else 'alpha'}/c{j}"
        marks = "w" if activity == "quiet" and not plain and ago < 1000 and g.next(3) == 0 else ""
        if not plain and g.next(10) == 0:
            marks += "s"
        elif activity in ("quiet", "working") and g.next(8) == 0:
            marks += "r"
        out.append([machines[i], f"c{i}", activity, ago, parent, marks])
    return out


def expected(chats):
    by_key = {f"{c[0]}/{c[1]}": c for c in chats}
    # A chat that names itself has no parent.
    parent = {key: "" if c[4] == key else c[4] for key, c in by_key.items()}
    under = {}
    for key in by_key:
        seen, at = {key}, key
        while True:
            up = parent[at]
            # A task another chat sent is in a line of its own, where nothing hangs under it. A sub-chat never is.
            if up not in by_key or ("r" in by_key[up][5] and not parent[up]):
                break
            if up in seen:
                at = key  # they name each other: nobody is the parent
                break
            seen.add(up)
            at = up
        if at != key:
            under[key] = at
    trees = {}
    for key, top in under.items():
        trees.setdefault(top, []).append(by_key[key])
    lines, stays = {}, []
    for top, subs in trees.items():
        asking = sum(c[2] in ("needs", "held") for c in subs)
        working = sum(c[2] in ("working", "stalled") for c in subs)
        parked = sum(c[2] == "parked" for c in subs)
        line = "1 sub-chat" if len(subs) == 1 else f"{len(subs)} sub-chats"
        if asking:
            line += ", 1 needs you" if asking == 1 else f", {asking} need you"
        if working:
            line += f", {working} working"
        if parked:
            line += f", {parked} parked"
        lines[top] = line
        if any(c[2] != "quiet" or "w" in c[5] or "s" in c[5] for c in [by_key[top], *subs]):
            stays.append(top)
    return {"under": under, "lines": lines, "stays": sorted(stays)}


def main():
    g = Rolls(SEED)
    rows = []
    for _ in range(FLEETS):
        off = ["beta"] if g.next(2) else []
        chats = fleet(g)
        rows.append(json.dumps({"off": off, "chats": chats, **expected(chats)}, separators=(",", ":")))
    out = pathlib.Path(__file__).with_name("sub_chat_fleets.json")
    out.write_text("[\n" + ",\n".join(rows) + "\n]\n")


if __name__ == "__main__":
    main()
