use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

pub(super) const NIGHTLY_URL: &str =
    "https://raw.githubusercontent.com/Hypfer/valetudo-nightly-builds/master/";

fn timestamp(date: &Value) -> Option<String> {
    Some(
        DateTime::parse_from_rfc3339(date.as_str()?)
            .ok()?
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Millis, true),
    )
}

pub(super) fn overview(data: &Value) -> Option<Vec<Value>> {
    let mut releases = Vec::new();
    for item in data
        .as_array()?
        .iter()
        .filter(|r| r["prerelease"] == false && r["draft"] == false)
    {
        releases.push(json!({
            "version":item["tag_name"].as_str()?,
            "releaseTimestamp":timestamp(&item["published_at"])?,
            "changelog":item["body"],
            "metaData":{"githubReleaseUrl":item["url"]}
        }));
    }
    releases.sort_by(|a, b| {
        b["releaseTimestamp"]
            .as_str()
            .cmp(&a["releaseTimestamp"].as_str())
    });
    Some(releases)
}

pub(super) fn nightly(branch: &Value, manifest: &Value) -> Option<Vec<Value>> {
    let commit = &branch["commit"];
    let change = &commit["commit"];
    let sha = commit["sha"].as_str()?;
    let message = change["message"].as_str()?;
    if sha.is_empty() || message.is_empty() {
        return None;
    }
    Some(vec![json!({
        "version":manifest["version"].as_str().unwrap_or(sha),
        "releaseTimestamp":timestamp(&change["committer"]["date"])?,
        "changelog":manifest["changelog"].as_str().unwrap_or(message),
        "metaData":{}
    })])
}

pub(super) fn select<'a>(
    releases: &'a [Value],
    current: &str,
    force: bool,
) -> Option<(&'a Value, bool)> {
    let newest = releases.first()?;
    if !force
        && let Some(index) = releases
            .iter()
            .position(|release| release["version"] == current)
    {
        // Upgrade a known installation one release at a time.
        return Some((&releases[index.saturating_sub(1)], index != 0));
    }
    Some((newest, true))
}

pub(super) fn binary_url(assets: &Value, nightly: bool, name: &str) -> Option<String> {
    if nightly {
        let suffix = name.strip_prefix("valetudo-")?;
        let arch = match suffix {
            "armv7" | "armv7.upx" | "armv7-lowmem" | "armv7-lowmem.upx" => "armv7",
            "aarch64" | "aarch64.upx" => "aarch64",
            _ => return None,
        };
        return Some(format!(
            "{NIGHTLY_URL}{arch}/valetudo{}",
            suffix.strip_prefix(arch)?
        ));
    }
    assets
        .as_array()?
        .iter()
        .find(|item| item["name"] == name)?["browser_download_url"]
        .as_str()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_ordered_and_unordered_original_overviews() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../backend/test/lib/updater/lib/update_provider/res/GithubValetudoUpdateProvider",
        );
        let load = |path: &str| {
            serde_json::from_slice::<Value>(&std::fs::read(root.join(path)).unwrap()).unwrap()
        };
        let expected = load("correctly_parsed_regular_overview_response.json");
        for file in [
            "regular_overview_response.json",
            "incorrectly_sorted_overview_response.json",
        ] {
            let parsed = overview(&load(file)).unwrap();
            assert_eq!(parsed.len(), expected.as_array().unwrap().len());
            for (index, release) in parsed.iter().enumerate() {
                assert_eq!(release, &expected[index]);
            }
        }
    }
    #[test]
    fn selection_uses_next_release_latest_unknown_and_force() {
        let list = ["3", "2", "1"].map(|version| json!({"version":version}));
        for (current, force, index, update) in [
            ("3", false, 0, false),
            ("0", false, 0, true),
            ("1", false, 1, true),
            ("3", true, 0, true),
        ] {
            assert_eq!(select(&list, current, force), Some((&list[index], update)));
        }
        assert_eq!(select(&[], "1", false), None);
    }
    #[test]
    fn nightly_uses_manifest_and_correct_asset_path() {
        let branch = json!({"commit":{"sha":"old","commit":{"message":"msg","committer":{"date":"2025-01-01T00:00:00Z"}}}});
        let releases = nightly(&branch, &json!({"version":"new","changelog":"note"})).unwrap();
        assert_eq!(releases[0]["version"], "new");
        assert_eq!(releases[0]["changelog"], "note");
        assert_eq!(
            binary_url(&Value::Null, true, "valetudo-armv7-lowmem.upx"),
            Some(format!("{NIGHTLY_URL}armv7/valetudo-lowmem.upx"))
        );
    }
}
