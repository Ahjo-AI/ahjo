//! Host's decision against heavy's and gpu-lock's, over the jobs that
//! really ran: `replay <record folder> <from ms> <until ms> [<load>...]`,
//! a load being `<samples.tsv>,<holds GiB>,<touches GiB>`.
//! The method and the bars were written on ahjo-cmkf before the first run.
//! It reads a copy of `/srv/data/host` and writes nothing.

#[cfg(target_os = "linux")]
mod record;
#[cfg(target_os = "linux")]
mod report;
#[cfg(target_os = "linux")]
mod rules;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;

    let mut arguments = std::env::args().skip(1);
    let mut next = |what: &str| arguments.next().with_context(|| format!("no {what}"));
    let folder = next("record folder")?;
    let from = next("start")?.parse()?;
    let until = next("end")?.parse()?;
    let loads: Vec<String> = arguments.collect();
    let record = record::load(folder.as_ref(), from, until)?;
    report::print(&record, &loads)
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("the record is of a Linux machine");
}
