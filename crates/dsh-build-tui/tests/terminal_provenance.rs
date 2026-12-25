//! Pins the resolved terminal dependencies, source manifests, and reviewed deltas.

use std::fs;
use std::path::Path;
use std::process::Command;

const RATATUI_VERSION: &str = "0.30.2";
const RATATUI_CORE_VERSION: &str = "0.1.2";
const CROSSTERM_VERSION: &str = "0.29.0";
const XAI_CRATES: [&str; 3] = [
    "xai-ratatui-textarea",
    "xai-grok-markdown-core",
    "xai-grok-markdown",
];

const TERMINAL_PATHS: &[&str] = &[
    "backend.rs",
    "frame.rs",
    "kitty.rs",
    "mod.rs",
    "sync.rs",
    "terminal.rs",
    "terminal/backend.rs",
    "terminal/buffers.rs",
    "terminal/cursor.rs",
    "terminal/init.rs",
    "terminal/inline.rs",
    "terminal/render.rs",
    "terminal/resize.rs",
];
const DELTA_ANCHORS: [(&str, &str); 8] = [
    ("D01", "terminal.rs"),
    ("D02", "frame.rs"),
    ("D02", "terminal/buffers.rs"),
    ("D03", "terminal/resize.rs"),
    ("D04", "terminal/resize.rs"),
    ("D05", "terminal/inline.rs"),
    ("D06", "terminal/resize.rs"),
    ("D07", "terminal/buffers.rs"),
];

const FORBIDDEN_WORDS: [&str; 6] = [
    "unsafe",
    "transmute",
    "LinkSpan",
    "set_frame_links",
    "flush_with_links",
    "osc8",
];

fn crate_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn read(rel: &str) -> String {
    fs::read_to_string(crate_dir().join(rel)).unwrap_or_else(|e| panic!("cannot read {rel}: {e}"))
}

/// Minimal std-only SHA-256 (test-only provenance pinning; no new dependencies).
mod sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    pub fn hex(data: &[u8]) -> String {
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let bit_len = (data.len() as u64).wrapping_mul(8);
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());

        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 64];
            for (i, word) in chunk.chunks_exact(4).enumerate() {
                w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
                (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let temp1 = hh
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(maj);
                hh = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            for (i, v) in [a, b, c, d, e, f, g, hh].into_iter().enumerate() {
                h[i] = h[i].wrapping_add(v);
            }
        }

        let mut out = Vec::with_capacity(32);
        for v in h {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[test]
fn sha256_impl_matches_known_vectors() {
    assert_eq!(
        sha256::hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256::hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

/// Extract `name = "X"` package blocks with their `version` and `source`.
fn packages(lock: &str) -> Vec<(&str, &str, Option<&str>)> {
    let mut out = Vec::new();
    for block in lock.split("[[package]]") {
        let mut name = None;
        let mut version = None;
        let mut source = None;
        for line in block.lines().take(12) {
            if let Some(v) = line.strip_prefix("name = ") {
                name = Some(v.trim_matches('"'));
            } else if let Some(v) = line.strip_prefix("version = ") {
                version = Some(v.trim_matches('"'));
            } else if let Some(v) = line.strip_prefix("source = ") {
                source = Some(v.trim_matches('"'));
            }
        }
        if let (Some(n), Some(v)) = (name, version) {
            out.push((n, v, source));
        }
    }
    out
}

#[test]
fn build_graph_keeps_local_xai_crates_without_inline_or_grok_git() {
    let manifest = read("Cargo.toml");
    assert!(
        !manifest.contains("xai-ratatui-inline"),
        "Cargo.toml must not reference xai-ratatui-inline (first-party terminal since S3)"
    );
    assert!(
        !manifest.contains("vendor/"),
        "Cargo.toml must not reference the old vendor/ tree"
    );
    let lock = read("Cargo.lock");
    assert!(
        !lock.contains("vendor/"),
        "Cargo.lock must not reference the old vendor/ tree"
    );
    let pkgs = packages(&lock);
    assert!(
        !pkgs
            .iter()
            .filter_map(|(_, _, source)| *source)
            .any(|source| {
                source.starts_with("git+")
                    && source.to_ascii_lowercase().contains("xai-org/grok-build")
            }),
        "Cargo.lock must not contain Grok Git sources"
    );
    assert!(
        !pkgs.iter().any(|(n, _, _)| *n == "xai-ratatui-inline"),
        "xai-ratatui-inline must be gone from the lockfile"
    );

    for (name, version) in [
        ("ratatui", RATATUI_VERSION),
        ("ratatui-core", RATATUI_CORE_VERSION),
        ("crossterm", CROSSTERM_VERSION),
    ] {
        let packages: Vec<_> = pkgs.iter().filter(|(n, _, _)| *n == name).collect();
        assert_eq!(packages.len(), 1, "expected one locked {name}");
        assert_eq!(packages[0].1, version, "{name} version drifted");
        assert_eq!(
            packages[0].2,
            Some("registry+https://github.com/rust-lang/crates.io-index")
        );
    }
    let core = lock
        .split("[[package]]")
        .find(|block| block.contains("name = \"ratatui-core\""))
        .expect("locked ratatui-core");
    assert!(core.contains(
        "checksum = \"cbb175c433c8e28a809d1f5773a2ae96e68c0ce40db865cbab1020bf33ae479c\""
    ));
    let ratcn = pkgs
        .iter()
        .find(|(name, _, _)| *name == "ratcn")
        .expect("ratcn is locked");
    assert!(
        ratcn
            .2
            .is_some_and(|source| source.ends_with("#f684a9042188a51d332e99a7ad435841513c8602"))
    );
    for (name, version) in [("ratatui-textarea", "0.9.4"), ("unicode-width", "0.2.3")] {
        assert_eq!(
            pkgs.iter()
                .find(|(dep, _, _)| *dep == name)
                .map(|entry| entry.1),
            Some(version)
        );
    }

    // The lockfile distinguishes remote sources from local crates but omits
    // local paths. Read Cargo's parsed manifest without resolving a second
    // build graph or downloading dependencies for other targets.
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--format-version=1",
            "--locked",
            "--offline",
        ])
        .current_dir(crate_dir())
        .output()
        .expect("run cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse cargo metadata");
    let product = metadata["packages"]
        .as_array()
        .expect("Cargo packages")
        .iter()
        .find(|package| package["name"] == "dsh-build-tui")
        .expect("dsh-build-tui package");
    let dependencies = product["dependencies"].as_array().expect("dependencies");
    let third_party = crate_dir()
        .join("../..")
        .canonicalize()
        .unwrap()
        .join("third_party");

    for name in XAI_CRATES {
        let locked: Vec<_> = pkgs.iter().filter(|(n, _, _)| *n == name).collect();
        assert_eq!(
            locked.len(),
            1,
            "expected one locked {name}, got {locked:?}"
        );
        assert_eq!(locked[0].2, None, "{name} must have a local source");

        let declared: Vec<_> = dependencies
            .iter()
            .filter(|dep| dep["name"] == name)
            .collect();
        assert_eq!(declared.len(), 1, "expected one direct {name} dependency");
        let dep = declared[0];
        let expected = third_party.join(name);
        assert_eq!(
            Path::new(dep["path"].as_str().expect("path dependency")),
            expected
        );
        assert_eq!(
            expected.canonicalize().expect("vendored crate directory"),
            expected
        );
        assert_eq!(dep.get("source"), Some(&serde_json::Value::Null));
        assert!(dep["kind"].is_null(), "{name} must be a normal dependency");
        assert!(dep["target"].is_null(), "{name} must apply to all targets");
        assert_eq!(dep["optional"].as_bool(), Some(false), "{name} is required");
    }
}

#[test]
fn first_party_terminal_delta_contract_is_pinned() {
    for (path, expected) in [
        (
            "provenance/ratatui-core-0.1.2-upstream.sha256",
            "9efca96374bce109486e552b9bfd67f02fc5ce5a6b42d8b6457adeccd51a8370",
        ),
        (
            "provenance/prepare-terminal.py",
            "9838b76c3a233ea6472a47c7f4fbc229a2ffbdda0340e44e09f4c517d2caa1bf",
        ),
        (
            "provenance/ratatui-core-0.1.2-terminal.patch",
            "d4943cd8934b4df881dc3e10de1a4e40d828ebba2328ecb376b3890457b376ee",
        ),
        (
            "provenance/terminal-output.sha256",
            "d15b670179620778a0e26cf0b9f6c8d5ba7b3d5e1f54001c8c9548f9d9739620",
        ),
    ] {
        assert_eq!(
            sha256::hex(read(path).as_bytes()),
            expected,
            "{path} drifted"
        );
    }
    for item in read("provenance/terminal-output.sha256").lines() {
        let (expected, path) = item.split_once("  ").expect("digest and path");
        assert_eq!(
            sha256::hex(&fs::read(crate_dir().join(path)).unwrap()),
            expected,
            "{path} drifted, replay provenance/refresh-terminal.sh"
        );
    }

    let terminal = read("src/terminal/terminal.rs");
    for id in 1..=7 {
        assert!(terminal.contains(&format!("// - D{id:02} (")));
    }
    for path in TERMINAL_PATHS {
        let source = read(&format!("src/terminal/{path}"));
        let tokens: Vec<_> = source
            .match_indices("DELTA-D")
            .map(|(start, _)| &source[start + 6..start + 9])
            .collect();
        let expected: Vec<_> = DELTA_ANCHORS
            .iter()
            .filter_map(|(token, anchor)| (anchor == path).then_some(*token))
            .collect();
        assert_eq!(tokens, expected, "{path} delta anchors drifted");
        if *path == "frame.rs" {
            assert!(source.lines().next().unwrap().starts_with("//! DELTA-D02 "));
        }
    }
}

#[test]
fn terminal_module_has_no_forbidden_vocabulary() {
    for entry in TERMINAL_PATHS {
        if *entry == "kitty.rs" {
            continue;
        }
        let src = read(&format!("src/terminal/{entry}"));
        let lowered = src.to_lowercase();
        for word in FORBIDDEN_WORDS {
            assert!(
                !lowered.contains(&word.to_lowercase()),
                "src/terminal/{entry} contains forbidden vocabulary {word:?}"
            );
        }
    }
}

#[test]
fn inline_quarantine_and_old_grok_checkout_are_gone() {
    // S4 (owner pre-authorization 2026-09-14): the S1 quarantine copy and the
    // pre-S1 gitignored clone must stay gone; the first-party module is the
    // only terminal implementation.
    assert!(
        !crate_dir()
            .join("../../third_party/xai-ratatui-inline-quarantine")
            .exists(),
        "the S1 quarantine must be deleted in S4"
    );
    assert!(
        !crate_dir().join("../../vendor/grok-build").exists(),
        "the gitignored vendored grok-build clone must never come back"
    );
}

#[test]
fn terminal_module_surface_is_narrow() {
    // The first-party terminal module must not re-export the removed vendored
    // surface (TerminalLike / emit_to_scrollback / resize helpers / segment
    // splitting). Only Terminal, Frame, BatchAppendBackend and
    // with_synchronized_output are public.
    let mod_rs = read("src/terminal/mod.rs");
    for exported in [
        "TerminalLike",
        "emit_to_scrollback",
        "split_into_line_segments",
        "resize_purge_rerender",
        "resize_viewport_height",
        "LinkSpan",
    ] {
        assert!(
            !mod_rs.contains(exported),
            "mod.rs must not re-export {exported}"
        );
    }
    let pubs: Vec<&str> = mod_rs
        .lines()
        .filter(|l| l.starts_with("pub use "))
        .collect();
    assert_eq!(pubs.len(), 4, "mod.rs re-exports drifted: {pubs:?}");
}
