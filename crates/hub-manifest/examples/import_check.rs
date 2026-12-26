//! Prints how Recomp Hub reads a `recomplauncher.json`: the manifest it builds and what it
//! leaves out. `cargo run -p hub-manifest --example import_check -- <file> [--toml]`
fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("usage: import_check <recomplauncher.json> [--toml]");
        std::process::exit(2);
    };
    let show_toml = args.next().as_deref() == Some("--toml");
    match hub_manifest::compat::load(std::path::Path::new(&path)) {
        Ok(imported) => {
            let m = &imported.manifest;
            let rows: usize = m.options.as_ref().map(|o| o.categories.iter().map(|c| c.rows.len()).sum()).unwrap_or(0);
            println!("ok: {} ({}), {} input(s), prepare: {}, option rows: {rows}", m.game.name, m.game.id, m.inputs.len(), m.prepare.is_some());
            for note in &imported.notes {
                println!("  left out: {note}");
            }
            if show_toml {
                println!("{}", imported.toml);
            }
        }
        Err(e) => {
            println!("refused: {e}");
            std::process::exit(1);
        }
    }
}
