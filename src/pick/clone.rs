//! New clones of projects named by a link: where they go, and the clone
//! itself.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::git::cli;
use crate::git::process::Supervisor;
use crate::git::remote::{self, Forge};

/// Long enough for a large repository over a slow link.
const TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Where a clone of `url` goes. `like` is the main worktree of a project
/// with the same owner on the same forge: the clone goes next to it, in the
/// same layout (`…/owner/name` or `…/owner/name/name`, which leaves room
/// for worktrees beside the main one). Without one, `template` decides,
/// with `{root}` (the first root), `{owner}` and `{name}` replaced.
pub fn destination(
    url: &str,
    like: Option<&Path>,
    roots: &[PathBuf],
    template: &str,
) -> Result<PathBuf> {
    let forge = remote::forge("origin", url)
        .with_context(|| format!("{url} is not a GitHub or GitLab project"))?;
    if let Some(like) = like
        && let (Some(parent), Some(own)) = (like.parent(), like.file_name())
    {
        // `…/owner/name/name`: a directory per project.
        if parent.file_name() == Some(own)
            && let Some(namespace) = parent.parent()
        {
            return Ok(namespace.join(&forge.name).join(&forge.name));
        }
        return Ok(parent.join(&forge.name));
    }
    let root = roots.first().context("no project roots configured")?;
    Ok(PathBuf::from(
        template
            .replace("{root}", &root.to_string_lossy())
            .replace("{owner}", &forge.owner)
            .replace("{name}", &forge.name),
    ))
}

/// Whether `like` is a project to put a clone of `forge` next to: same
/// forge host and owner.
pub fn is_sibling(forge: &Forge, other: &Forge) -> bool {
    forge.host == other.host && forge.owner.eq_ignore_ascii_case(&other.owner)
}

/// Clones `url` into `dest`, which must not exist. A failed or stopped
/// clone leaves nothing behind.
pub fn clone(supervisor: &Supervisor, url: &str, dest: &Path) -> Result<()> {
    cli::ensure_version()?;
    if dest.exists() {
        bail!("{} already exists", dest.display());
    }
    let parent = dest.parent().context("no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    let mut command = cli::git(parent);
    command.args(["clone", "--quiet", "--", url]).arg(dest);
    if let Err(error) = supervisor.run(command, parent, TIMEOUT, None) {
        let _ = fs::remove_dir_all(dest);
        return Err(error.context(format!("git clone {url}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_follows_the_layout_of_its_siblings() {
        let url = "git@gitlab.com:org/new.git";
        let roots = [PathBuf::from("/w")];
        let nested = destination(url, Some(Path::new("/w/bb/old/old")), &roots, "").unwrap();
        assert_eq!(nested, Path::new("/w/bb/new/new"));
        let flat = destination(url, Some(Path::new("/w/org/old")), &roots, "").unwrap();
        assert_eq!(flat, Path::new("/w/org/new"));
        let templated = destination(url, None, &roots, "{root}/{owner}/{name}/{name}").unwrap();
        assert_eq!(templated, Path::new("/w/org/new/new"));
        assert!(destination("/local/path", None, &roots, "{root}").is_err());
    }
}
