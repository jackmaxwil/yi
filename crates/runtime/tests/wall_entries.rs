//! The entries the parser every wall shares (`rlm.run`'s words, a plan delegate's wall) takes.

use std::path::Path;

use yi_runtime::Wall;

fn wall(words: serde_json::Value) -> Result<Wall, String> {
    Wall::from_kwargs(
        words.as_object().ok_or("not an object")?,
        Path::new("/repo"),
    )
}

/// Dies when an entry that walls nothing is taken silently: a glob or an empty path, read as
/// a literal prefix, and a URL with no scheme, which no fetched address ever starts with.
#[test]
fn an_entry_that_would_wall_nothing_is_refused_naming_why() {
    for (key, entry, said) in [
        ("deny_write", "*.env", "not globs"),
        ("deny_read", "secrets/**", "not globs"),
        ("deny_write", "a?b", "not globs"),
        ("deny_read", "", "empty"),
        ("deny_url", "example.com", "with their scheme"),
        ("deny_url", "", "with their scheme"),
        ("deny_url", "://x", "with their scheme"),
    ] {
        let refused = wall(serde_json::json!({ key: [entry] }))
            .err()
            .unwrap_or_default();
        assert!(refused.contains(said), "{key} {entry:?}: {refused}");
    }
    let kept =
        wall(serde_json::json!({"deny_write": ["app/[id]", "."], "deny_url": ["history://"]}));
    assert!(kept.is_ok(), "{kept:?}");
}

/// Dies when a wall misses an address by case: a scheme and a web host fold, a path does not.
#[test]
fn a_url_prefix_matches_its_scheme_and_host_in_any_case() -> Result<(), Box<dyn std::error::Error>>
{
    let wall =
        wall(serde_json::json!({"deny_url": ["HTTPS://Example.COM/Docs", "LOCAL://notes"]}))?;
    let check = |url: &str| -> Result<bool, Box<dyn std::error::Error>> {
        let url: yi_types::url::Url = url.parse()?;
        Ok(wall.check_url(&url, Path::new("/repo")).is_some())
    };
    assert!(check("https://example.com/Docs/a")?);
    assert!(check("HTTPS://EXAMPLE.com/Docs")?);
    assert!(
        !check("https://example.com/docs/a")?,
        "a path is case-sensitive"
    );
    assert!(check("local://notes/a.txt")?);
    assert!(
        !check("local://Notes/a.txt")?,
        "a local path is case-sensitive"
    );
    Ok(())
}

/// Dies with a `deny_write` inside `.git` accepted where the sandbox only grants (Linux): `.git`
/// is then granted one child at a time and git can create no `index.lock`, so every contained
/// `git commit` fails unexplained. Seatbelt denies the entry alone, so macOS keeps it.
#[test]
fn a_deny_write_inside_git_is_refused_only_where_the_sandbox_grants() {
    let git_dir = yi_runtime::wall::walls_git_dir;
    for inside in ["/repo/.git", "/repo/.git/hooks", "/repo/sub/.git/config"] {
        assert!(git_dir(Path::new(inside), true), "{inside} on Linux");
        assert!(!git_dir(Path::new(inside), false), "{inside} on macOS");
    }
    for outside in ["/repo/docs", "/repo/.github", "/repo/.gitignore", "/repo"] {
        assert!(!git_dir(Path::new(outside), true), "{outside}");
    }
}
