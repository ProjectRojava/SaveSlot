//! Spike S24 (Phase 17a): can `gix` answer what SaveSlot would ask of Git, read-only and without a
//! `git` process? Run as `s24 <repository> <tracked-path> <ignored-path>`; prints the answers and
//! how long each took. The fixture comes from `../make-repo.sh`. A fourth argument, `reduced`,
//! opens the repository with reduced trust, so programs its own config names (`filter.*.clean`)
//! are not run.

use std::time::Instant;

use gix::bstr::ByteSlice as _;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn main() -> Res<()> {
    let mut args = std::env::args().skip(1);
    let (Some(path), Some(tracked), Some(ignored)) = (args.next(), args.next(), args.next()) else {
        return Err("usage: s24 <repository> <tracked-path> <ignored-path> [reduced]".into());
    };
    let reduced = args.next().as_deref() == Some("reduced");

    let t = Instant::now();
    let repo = if reduced {
        gix::open_opts(
            path,
            gix::open::Options::default().with(gix::sec::Trust::Reduced),
        )?
    } else {
        gix::open(path)?
    };
    println!("open          {:>8.2?}", t.elapsed());

    let t = Instant::now();
    let branch = repo.head_name()?.map(|n| n.shorten().to_string());
    println!("branch        {:>8.2?}  {branch:?}", t.elapsed());

    for run in 1..=3 {
        let t = Instant::now();
        let (mut staged, mut modified, mut deleted, mut untracked, mut other) = (0, 0, 0, 0, 0);
        let items = repo
            .status(gix::progress::Discard)?
            .untracked_files(gix::status::UntrackedFiles::Files)
            .into_iter(None)?;
        for item in items {
            use gix::status::Item;
            use gix::status::index_worktree::Item as Work;
            use gix::status::plumbing::index_as_worktree::{Change, EntryStatus};
            match item? {
                Item::TreeIndex(_) => staged += 1,
                Item::IndexWorktree(Work::Modification { status, .. }) => match status {
                    EntryStatus::Change(Change::Removed) => deleted += 1,
                    EntryStatus::Change(_) => modified += 1,
                    // Only the stat data is out of date; the content is the same.
                    EntryStatus::NeedsUpdate(_) => {}
                    _ => other += 1,
                },
                Item::IndexWorktree(Work::DirectoryContents { .. }) => untracked += 1,
                Item::IndexWorktree(Work::Rewrite { .. }) => other += 1,
            }
        }
        println!(
            "status #{run}     {:>8.2?}  staged {staged}, modified {modified}, deleted {deleted}, \
             untracked {untracked}, other {other}",
            t.elapsed()
        );
    }

    let t = Instant::now();
    let entry = repo
        .head_tree()?
        .lookup_entry_by_path(&tracked)?
        .ok_or("the path is not in HEAD")?;
    let bytes = entry.object()?.data.len();
    println!("HEAD blob     {:>8.2?}  {bytes} bytes", t.elapsed());

    let t = Instant::now();
    let index = repo.index_or_empty()?;
    let mut rules = repo.excludes(
        &index,
        None,
        gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
    )?;
    let out = rules.at_entry(ignored.as_bytes().as_bstr(), None)?.is_excluded();
    let kept = rules.at_entry(tracked.as_bytes().as_bstr(), None)?.is_excluded();
    println!(
        "ignore rules  {:>8.2?}  {ignored}: {out}, {tracked}: {kept}",
        t.elapsed()
    );
    Ok(())
}
