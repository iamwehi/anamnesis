use sha2::{Digest, Sha256};

pub type Hash = [u8; 32];

pub fn sha256(data: &[u8]) -> Hash {
    Sha256::digest(data).into()
}

/// `label(L, a, b, ...)`: the ASCII bytes of `L`, one zero byte, then the parts.
pub fn label(name: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + 1 + parts.iter().map(|p| p.len()).sum::<usize>());
    out.extend(name.as_bytes());
    out.push(0);
    parts.iter().for_each(|p| out.extend(*p));
    out
}

pub fn h(name: &str, data: &[u8]) -> Hash {
    sha256(&label(name, &[data]))
}

pub fn account_id(genesis: &[u8]) -> Hash {
    h("hl/v1/account-id", genesis)
}

/// Not in the specification, which leaves the app ID open: binding it to the app's keys means nobody can choose one.
pub fn app_id(sign_pk: &[u8; 32], kem_pk: &[u8]) -> Hash {
    sha256(&label("hl/v1/app-id", &[sign_pk, kem_pk]))
}

/// Whether something can be sealed to this X-Wing public key. ML-KEM-768 wants 768 numbers of 12 bits below 3329 (FIPS
/// 203, section 7.2). Without a secret, so that the server can refuse what would stop the others from changing a key.
pub fn is_kem_pk(key: &[u8]) -> bool {
    let numbers = |b: &[u8; 3]| {
        let [a, b, c] = b.map(u16::from);
        (a | ((b & 0x0f) << 8)) < 3329 && ((b >> 4) | (c << 4)) < 3329
    };
    key.len() == 1216 && key[..1152].as_chunks::<3>().0.iter().all(numbers)
}
