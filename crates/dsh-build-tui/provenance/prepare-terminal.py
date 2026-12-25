#!/usr/bin/env python3
"""Extract the production Rust from the published Ratatui Core terminal files."""

from pathlib import Path
import sys

source, destination = map(Path, sys.argv[1:])
modules = (
    "terminal.rs",
    "terminal/backend.rs",
    "terminal/buffers.rs",
    "terminal/cursor.rs",
    "terminal/init.rs",
    "terminal/inline.rs",
    "terminal/render.rs",
    "terminal/resize.rs",
)

for relative in modules:
    original = (source / "src" / relative).read_text(encoding="utf-8")
    production = original.split("\n#[cfg(test)]\n", 1)[0]
    lines = (
        line
        for line in production.splitlines()
        if not line.lstrip().startswith(("//!", "///", "#![deny(missing_docs)]"))
    )
    local = destination / "src/terminal" / relative
    local.parent.mkdir(parents=True, exist_ok=True)
    local.write_text(("\n".join(lines)).strip() + "\n", encoding="utf-8")
