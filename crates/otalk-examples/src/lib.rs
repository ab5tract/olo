//! The otalk pilot apps and their disposable profiles. The executable ships
//! the same editable files that a developer can open from the data tree.

mod profile;

pub use profile::{CLOCK_MS, Profile, SEED, ZONE, seed, seed_large};

use anyhow::{Result, ensure};
use otalk_package::Package;

macro_rules! package {
    ($id:literal, $($module:literal),+ $(,)?) => {{
        const MANIFEST: &[u8] = include_bytes!(concat!("../../../data/otalk/apps/", $id, "/manifest.json"));
        let package = Package {
            manifest: serde_json::from_slice(MANIFEST)?,
            files: [
                ("catalogs/en.json".into(), include_bytes!(concat!("../../../data/otalk/apps/", $id, "/catalogs/en.json")).to_vec()),
                ("catalogs/de.json".into(), include_bytes!(concat!("../../../data/otalk/apps/", $id, "/catalogs/de.json")).to_vec()),
                $(($module.into(), include_bytes!(concat!("../../../data/otalk/apps/", $id, "/", $module)).to_vec())),+
            ].into(),
        };
        package.validate()?;
        package
    }};
}

fn hours() -> Result<Package> {
    Ok(package!("hours", "app.otalk", "week.otalk", "entry.otalk", "checks.otalk", "spec.md"))
}

/// Install in dependency order. Billing needs the schema and offer exported by Hours.
pub fn embedded() -> Result<Vec<Package>> {
    Ok(vec![hours()?, package!("billing", "app.otalk", "invoice.otalk", "checks.otalk", "spec.md"), package!("notebook", "app.otalk", "files.otalk", "search.otalk", "checks.otalk", "spec.md")])
}

/// A layer travels on its own. Each pair contains its ID and its complete source.
pub fn layers() -> Vec<(&'static str, &'static str)> {
    vec![
        ("weekly-totals", include_str!("../../../data/otalk/layers/weekly-totals.otalk")),
        ("section-counts", include_str!("../../../data/otalk/layers/section-counts.otalk")),
        ("entry-count", include_str!("../../../data/otalk/layers/entry-count.otalk")),
    ]
}

/// Simulate the two earlier releases directly from the current source.
/// Version 1 assumed all days had 24 hours. Version 3 renamed the grouping
/// function while keeping its published ID.
pub fn hours_release(version: u32) -> Result<Package> {
    ensure!((1..=3).contains(&version), "Choose Hours version 1, 2 or 3.");
    let mut package = hours()?;
    package.manifest.version = version;
    if version < 3 {
        let mut source = str::from_utf8(&package.files["week.otalk"])?.to_owned();
        ensure!(source.contains("fn week(") && source.contains("in week("), "The grouping function changed.");
        source = source.replace("week(", "dailyGroups(");
        if version == 1 {
            let boundary = "let next = day.plus(days: 1).start";
            ensure!(source.contains(boundary), "The day boundary calculation changed.");
            source = source.replace(boundary, "let next = day.start + 24h");
        }
        package.files.insert("week.otalk".into(), source.into_bytes());
    }
    Ok(package)
}
