#!/usr/bin/env python3
"""Self time per function from a macOS `sample` report, split by thread.

    python3 -I bench/sample-top.py REPORT [--top N]

Reads the call graph, takes each node's own samples (its count minus its children's), drops the
samples spent waiting (kevent, condition variables, semaphores, sleeps, Mach messages), and prints:
the busy and waiting samples of every thread; the top functions of the engine's reactor threads
(`mtproto-*`, what the app runs) with their share of those threads' busy samples; and the top
functions of the whole process (which adds the bench driver and its channel). Rust names are
demangled with c++filt (which reads v0 symbols)."""

import re
import subprocess
import sys
from collections import Counter, defaultdict

WAITING = re.compile(
    r"kevent|__psynch_cvwait|__semwait_signal|semaphore_wait|semaphore_timedwait|mach_msg2?_trap|__workq_kernreturn"
    r"|__select|__ulock_wait|__psynch_mutexwait|nanosleep|__sigsuspend|__wait4|__read_nocancel|__poll"
)
LINE = re.compile(r"^(\s*[+!:| ]*)(\d+) (.*)$")
NAME = re.compile(r"^(.*?)\s+\(in ([^)]+)\)")


def parse(path):
    """{thread name: Counter(function -> self samples)}"""
    selfs = defaultdict(Counter)
    in_graph = False
    thread = None
    stack = []  # [depth, count, children, name]

    def pop_to(depth):
        while stack and stack[-1][0] >= depth:
            node_depth, count, children, name = stack.pop()
            if thread is not None and name is not None:
                selfs[thread][name] += max(count - children, 0)

    with open(path, errors="replace") as report:
        for raw in report:
            line = raw.rstrip("\n")
            if line.startswith("Call graph:"):
                in_graph = True
                continue
            if not in_graph:
                continue
            if line.startswith("Total number in stack") or line.startswith("Sort by top of stack"):
                pop_to(-1)
                break
            match = LINE.match(line)
            if not match:
                continue
            prefix, count, rest = match.groups()
            depth = len(prefix)
            count = int(count)
            if "+" not in prefix and rest.startswith("Thread_"):
                pop_to(-1)
                label = rest.split(":", 1)[1].strip() if ":" in rest else rest
                thread = re.sub(r"\s+\(serial\)$", "", label) or rest
                stack = [[depth, count, 0, None]]
                continue
            pop_to(depth)
            if stack:
                stack[-1][2] += count
            name_match = NAME.match(rest)
            name = f"{name_match.group(1)} ({name_match.group(2)})" if name_match else rest
            stack.append([depth, count, 0, name])
        pop_to(-1)
    return selfs


def demangle(names):
    names = list(names)
    if not names:
        return {}
    try:
        output = subprocess.run(["c++filt"], input="\n".join(names), capture_output=True, text=True, check=True).stdout
        return dict(zip(names, output.split("\n")))
    except (OSError, subprocess.CalledProcessError):
        return {name: name for name in names}


def table(counter, top, title):
    busy = sum(count for name, count in counter.items() if not WAITING.search(name))
    print(f"{title}: {busy} busy samples")
    shown = [(name, count) for name, count in counter.most_common() if not WAITING.search(name)][:top]
    readable = demangle(name.split(" (", 1)[0] for name, _ in shown)
    for name, count in shown:
        symbol, _, library = name.partition(" (")
        print(f"{100.0 * count / max(busy, 1):6.2f}%  {count:7d}  {readable.get(symbol, symbol)} ({library}")
    print()


def main():
    path = sys.argv[1]
    top = int(sys.argv[sys.argv.index("--top") + 1]) if "--top" in sys.argv else 30
    selfs = parse(path)
    print("thread                                   busy  waiting")
    engine = Counter()
    everything = Counter()
    for thread, counter in sorted(selfs.items(), key=lambda item: -sum(item[1].values())):
        waiting = sum(count for name, count in counter.items() if WAITING.search(name))
        busy = sum(counter.values()) - waiting
        print(f"{thread[:38]:38} {busy:7d} {waiting:8d}")
        everything.update(counter)
        if thread.startswith("mtproto-"):
            engine.update(counter)
    print()
    table(engine, top, "Engine reactor threads (mtproto-*), self time")
    table(everything, top // 2, "Whole client process, self time")


if __name__ == "__main__":
    main()
