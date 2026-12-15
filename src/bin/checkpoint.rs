use anyhow::{bail, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
};
use your_coin::{storage::MAX_CHECKPOINT, Config, Storage};
fn main() -> Result<()> {
    let a: Vec<_> = std::env::args().skip(1).collect();
    let [op, config, path, args @ ..] = a.as_slice() else {
        bail!("checkpoint export CONFIG FILE | import CONFIG FILE SHA256")
    };
    let cfg = Config::load(config)?;
    cfg.validate_genesis()?;
    let db = Storage::open(&cfg.data_dir)?;
    match (op.as_str(), args) {
        ("export", []) => {
            let data = db.export_checkpoint(&cfg)?;
            let mut f = File::create_new(path)?;
            f.write_all(&data)?;
            f.sync_all()?;
            println!("{}", hex::encode(Sha256::digest(&data)))
        }
        ("import", [pin]) => {
            let mut data = vec![];
            File::open(path)?
                .take(MAX_CHECKPOINT + 1)
                .read_to_end(&mut data)?;
            println!("height {}", db.import_checkpoint(&cfg, &data, pin)?)
        }
        _ => bail!("checkpoint export CONFIG FILE | import CONFIG FILE SHA256"),
    }
    Ok(())
}
