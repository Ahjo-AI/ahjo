//! `lamps serve`, `lamps light <lamp>` and `lamps dim <lamp>`: a product's
//! whole program, as thin as a real one, for `tests/`. `LAMPS_RELEASE` says
//! which of its releases it is; the first when unset.

mod product;

use std::process::ExitCode;

use ahjo_core::Error;
use ahjo_node_kit::product::{Instance, OLDER_SERVER, serve};
use product::{LampLit, LightLamp, SetLamp};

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
    let number = match std::env::var("LAMPS_RELEASE") {
        Ok(number) => number.parse()?,
        Err(_) => 1,
    };
    let (product, areas) = product::release(number);
    let instance = Instance::find(product, None)?;
    let lit = match args {
        [verb] if verb == "serve" => {
            let _server = serve(&instance, areas).await?;
            println!("ready");
            return std::future::pending().await;
        }
        [verb, lamp] if verb == "light" => light(number, &instance, lamp).await?,
        // New in the second release.
        [verb, lamp] if verb == "dim" && number > 1 => {
            let dim = SetLamp {
                lamp: lamp.clone(),
                percent: 20,
                shade: None,
            };
            instance.call(&dim).await?
        }
        _ => anyhow::bail!("usage: lamps serve | lamps light <lamp> | lamps dim <lamp>"),
    };
    println!("{} lit in {}", lit.lamp, lit.room);
    Ok(())
}

/// How each release lights a lamp: the second sends the new form, and the
/// old one to a server that does not have the new one yet.
async fn light(number: usize, instance: &Instance, lamp: &str) -> Result<LampLit, Error> {
    let old = LightLamp { lamp: lamp.into() };
    let new = SetLamp {
        lamp: lamp.into(),
        percent: 100,
        shade: None,
    };
    if number == 1 {
        return instance.call(&old).await;
    }
    match instance.call(&new).await {
        Err(error) if number == 2 && error.code == OLDER_SERVER => instance.call(&old).await,
        answer => answer,
    }
}
