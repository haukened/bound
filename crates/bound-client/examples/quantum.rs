//! Prototype P24: seals for keys that CryptoKit made, and opens with what CryptoKit's keys gave.
use bound_client::hybrid::{Halves, open_with_halves, seal_to};
fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|n| u8::from_str_radix(&text[n..n + 2], 16).unwrap()).collect()
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [info, context, plain] = [b"info".as_slice(), b"context", b"a file key of thirty-two bytes!!"];
    match args[0].as_str() {
        "seal" => {
            let mut rng = hpke::rand_core::UnwrapErr(getrandom::SysRng);
            let sealed = seal_to(&hex(&args[1]).try_into().unwrap(), info, context, plain, &mut rng).unwrap();
            println!("{}", sealed.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        _ => {
            let [a, b, c, sealed] = [1, 2, 3, 4].map(|n| hex(&args[n]));
            let halves = Halves { ml_kem: &a.try_into().unwrap(), p256: &b.try_into().unwrap(), own_point: &c.try_into().unwrap() };
            assert_eq!(open_with_halves(&halves, info, context, &sealed).unwrap(), plain);
            assert!(open_with_halves(&halves, info, b"other", &sealed).is_err());
            println!("opened");
        }
    }
}
