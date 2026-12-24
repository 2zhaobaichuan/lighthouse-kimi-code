use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const NODE280_FILES: [(&str, u64, &str); 12] = [
    (
        "README.md",
        17048,
        "ffa340b4f331581b612caaeb83ede04884ce2d59243803b4e9470d3a649fceb2",
    ),
    (
        "SYSTEM.md",
        17006,
        "fa7155574f9d8c6d7ba221066019b286aa7b636c5d1efd33a2b441b2c413c7fb",
    ),
    (
        "assets/接手必读模板.md",
        8332,
        "bec9c0aa04b39966bca83c93b7f7aa631f2e33487be7202a7ccf6bf8592e6b19",
    ),
    (
        "assistant/lib.mjs",
        108572,
        "5575139d33ebec932c4d856fa2b5114aa3a3953996e2c7dc99683b9eb0d33e41",
    ),
    (
        "assistant/mcp-server.mjs",
        75563,
        "ce6dcfd72c9cb48943efeb0181e84bc03ddc3cb43275b63698894c146ff6b013",
    ),
    (
        "assistant/selftest.mjs",
        150101,
        "86b71aa66bcd5ab4633ccdbbfebebccc5a4b1fd2cdad607c455f354754eb24b5",
    ),
    (
        "commands/init.md",
        3338,
        "2a1687551f45a25ff2e55e15a599e03295b72760914d29af8cf6f3dec15ba20d",
    ),
    (
        "commands/selftest.md",
        1246,
        "66bdea786d564abac1a95eab840544231fb0e4e29a7a52ea36eac34e16ae55ae",
    ),
    (
        "commands/status.md",
        1618,
        "b99d550fbdc61aa62b38db6516e68094823bd27d35dff240b2ca59e0c0b83d21",
    ),
    (
        "hooks/context-guard.mjs",
        22019,
        "8a6c650483fc8ecdd8d68b40b5498b1642c035cc95ce122adc53303b508d1fb7",
    ),
    (
        "kimi.plugin.json",
        4610,
        "62fcfedbec46eafaa9e9f8e2185ed1d95fb08503f473fd5db5c6facd2ebe2f72",
    ),
    (
        "skills/lighthouse-protocol/SKILL.md",
        15590,
        "110fd0cdc2628883d19352ed3e3f0a9739769b9dc7bec5ad905782df0e1048f4",
    ),
];

pub const NODE280_TOTAL_BYTES: u64 = 425043;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut msg = bytes.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (k, wi) in K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(*wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let vals = [a, b, c, d, e, f, g, hh];
        for (dst, v) in h.iter_mut().zip(vals) {
            *dst = dst.wrapping_add(v);
        }
    }

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for word in h {
        for b in word.to_be_bytes() {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn collect_regular_files(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {} failed: {e}", dir.display()));
    for entry in entries {
        let entry = entry.expect("dir entry");
        let ft = entry.file_type().expect("file type");
        let path = entry.path();
        if ft.is_dir() {
            collect_regular_files(&path, root, out);
        } else {
            assert!(
                ft.is_file(),
                "symlink or non-regular entry forbidden: {}",
                path.display()
            );
            let rel = path
                .strip_prefix(root)
                .expect("strip fixture root")
                .components()
                .map(|c| c.as_os_str().to_str().expect("utf8 path component"))
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path));
        }
    }
}

pub fn verify_node280_fixture(root: &Path) {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "sha256 self-check empty digest"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "sha256 self-check abc digest"
    );
    assert_eq!(
        NODE280_FILES.iter().map(|(_, b, _)| *b).sum::<u64>(),
        NODE280_TOTAL_BYTES,
        "table bytes sum equals NODE280_TOTAL_BYTES"
    );

    let mut found = Vec::new();
    collect_regular_files(root, root, &mut found);
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        found.len(),
        12,
        "fixture must contain exactly 12 regular files"
    );

    let found_rels: Vec<&str> = found.iter().map(|(r, _)| r.as_str()).collect();
    let mut expected_rels: Vec<&str> = NODE280_FILES.iter().map(|(r, _, _)| *r).collect();
    expected_rels.sort_unstable();
    let expected_set: BTreeSet<&str> = expected_rels.iter().copied().collect();
    assert_eq!(expected_set.len(), 12, "table relative paths unique");
    assert_eq!(
        found_rels, expected_rels,
        "fixture relative path set mismatch"
    );

    let mut total = 0u64;
    for ((rel, expected_bytes, expected_sha), (_, path)) in NODE280_FILES.iter().zip(found.iter()) {
        let meta = fs::symlink_metadata(path).expect("symlink metadata");
        assert!(meta.is_file() && !meta.file_type().is_symlink());
        assert_eq!(meta.len(), *expected_bytes, "metadata bytes mismatch {rel}");
        let data = fs::read(path).expect("read fixture file");
        assert_eq!(
            data.len() as u64,
            *expected_bytes,
            "read bytes mismatch {rel}"
        );
        assert_eq!(sha256_hex(&data), *expected_sha, "sha256 mismatch {rel}");
        total += data.len() as u64;
    }
    assert_eq!(total, NODE280_TOTAL_BYTES, "fixture total bytes mismatch");
}

pub struct MaterializedFixture {
    base: PathBuf,
}

impl MaterializedFixture {
    pub fn path(&self) -> PathBuf {
        self.base.join("lighthouse")
    }
}

impl Drop for MaterializedFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn copy_fixture_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create fixture dst dir");
    for entry in fs::read_dir(src).expect("read fixture src dir") {
        let entry = entry.expect("fixture dir entry");
        let ft = entry.file_type().expect("fixture file type");
        let target = dst.join(entry.file_name());
        if ft.is_dir() {
            copy_fixture_tree(&entry.path(), &target);
        } else if ft.is_file() {
            fs::copy(entry.path(), &target).expect("copy fixture file");
        }
    }
}

pub fn materialize_node280_fixture(repo_fixture_dir: &Path) -> MaterializedFixture {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!(
        "lh-node280-mat-{}-{nanos}-{seq}",
        std::process::id()
    ));
    let target_root = base.join("lighthouse");
    copy_fixture_tree(repo_fixture_dir, &target_root);
    for rel in [
        "assistant/lib.mjs",
        "assistant/mcp-server.mjs",
        "assistant/selftest.mjs",
        "hooks/context-guard.mjs",
    ] {
        let renamed = target_root.join(format!("{rel}.fixture"));
        fs::rename(&renamed, target_root.join(rel)).expect("restore .mjs fixture name in temp");
    }
    MaterializedFixture { base }
}
