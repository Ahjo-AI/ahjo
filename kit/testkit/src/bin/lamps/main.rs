//! `lamps serve` and `lamps light <lamp>`: a product's whole program, as
//! thin as a real one, for `tests/product.rs`.

mod product;

use std::process::ExitCode;

use ahjo_node_kit::product::{Instance, serve};
use product::{AREAS, LAMPS, LightLamp};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lamps: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[String]) -> anyhow::Result<()> {
    let instance = Instance::find(LAMPS, None)?;
    match args {
        [verb] if verb == "serve" => {
            let _server = serve(&instance, AREAS).await?;
            println!("ready");
            std::future::pending().await
        }
        [verb, lamp] if verb == "light" => {
            let lit = instance.call(&LightLamp { lamp: lamp.clone() }).await?;
            println!("{} lit in {}", lit.lamp, lit.room);
            Ok(())
        }
        _ => anyhow::bail!("usage: lamps serve | lamps light <lamp>"),
    }
}
