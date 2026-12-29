//! `brain status` on the backup of the originals.

use std::fs::File;
use std::time::{Duration, SystemTime};

use super::{Home, holds};

#[test]
fn a_backup_that_has_not_succeeded_for_two_days_is_told() {
    let home = Home::new();
    let file = home.dir.path().join("backed-up");
    let mut set = std::fs::read_to_string(home.file()).unwrap();
    set.push_str(&format!(
        "[brain.backup]\nsucceeded = '{}'\n",
        file.display()
    ));
    std::fs::write(home.file(), set).unwrap();
    let _serving = home.serve();
    let named = file.display().to_string();

    let none = "The backup of the originals has no success on record";
    holds(&home.brain(&["status"]), &[none, &named]);

    let backed_up = File::create(&file).unwrap();
    let hours = |ago: u64| SystemTime::now() - Duration::from_secs(ago * 60 * 60);
    backed_up.set_modified(hours(47)).unwrap();
    assert!(!home.brain(&["status"]).contains("backup"));
    assert!(home.json(&["status"])["backup_fault"].is_null());

    backed_up.set_modified(hours(49)).unwrap();
    let day = jiff::Zoned::try_from(hours(49)).unwrap();
    let since = format!("has not succeeded since {}", day.strftime("%Y-%m-%d"));
    holds(&home.brain(&["status"]), &[&since, &named]);
}

#[test]
fn a_brain_without_a_backup_says_nothing_of_one() {
    let home = Home::new();
    let _serving = home.serve();
    assert!(!home.brain(&["status"]).contains("backup"));
}
