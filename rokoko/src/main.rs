mod config;
mod das;
mod encode;
mod group_norm;
mod package;
mod proof;
mod prover;
mod report;
mod sampler;
mod tree;
mod verifier;
mod wire;

use config::Config;
use report::{Proved, Report, Verified};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["prove", name, path] => {
            let config = Config::named(name);
            let (bytes, prover) = prover::run(&config, 0x5EED);
            let file_bytes = package::save(path, &config, &bytes);
            println!("{}", Proved { cfg: &config, prover, path, file_bytes });
        }
        ["verify", path] => {
            let (config, bytes) = package::load(path);
            let verifier = verifier::run(&config, &bytes);
            println!("{}", Verified { cfg: &config, verifier, path });
        }
        ["prove" | "verify", ..] | [_, _, ..] => {
            panic!("usage: ajtai-merkle [config] | prove <config> <file> | verify <file>")
        }
        [] | [_] => {
            let config = args.first().map_or_else(Config::default, |name| Config::named(name));
            let (bytes, prover) = prover::run(&config, 0x5EED);
            let verifier = verifier::run(&config, &bytes);
            println!("{}", Report { cfg: &config, prover, verifier });
        }
    }
}
