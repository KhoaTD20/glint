//! What a tab runs in its lane, with progress and Cancel: a selection staged out of archives for Windows' file engine
//! to copy from, Compress, Pack archive, Extract Here and Extract Folder.

use super::copies::check_ratio;
use super::extract::Extraction;
use super::open::spot;
use super::read::ItemIndex;
use super::tree::{ROOT, Tree};
use super::{Error, Failure, Opened, StageProgress, add, compress, extract, guarded, is_inside, is_read_only, state};
use crate::fsx;
use crate::host::async_runtime::spawn_blocking;
use crate::host::ipc::Channel;
use crate::marks::caps::keeps_streams;
use crate::xray::DownloadMark;
use glint_model::archives::CompressFormat;
use glint_model::better_names::without_number;
use glint_model::paths::into_text;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A file that couldn't be had (password-protected, damaged…), with the reason.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// The path as the window writes it.
    pub path: String,
    /// Why it couldn't be extracted, as a sentence.
    pub reason: String,
}

/// What files are staged out of archives for, which decides how long their folder stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StagePurpose {
    /// A copy made in Glint, whose folder is deleted once the copy is done.
    Copy,
    /// Files for the clipboard or a drag, whose folder Glint deletes once they are off the clipboard.
    Out,
    /// Files that a program opens, chosen in its file dialog: read-only copies, whose folder stays as the one of
    /// [`Self::Out`] does.
    Program,
}

/// What a staging, a compression, an addition to an archive or an extraction made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Staged {
    /// The folder they're in, to delete once they're copied. After [`archive_extract_beside`] into a folder, that folder; after
    /// Extract Here and Pack archive, the archive's folder.
    pub folder: String,
    /// The copy of each item asked for (in that order) that could be made, folders with what they hold. After
    /// Compress or Pack archive, the archive is `paths[0]`, and after [`archive_extract_beside`] they are what it made.
    pub paths: Vec<String>,
    /// Files that couldn't be extracted, and why.
    pub skipped: Vec<Skipped>,
    /// The bytes the extracted files take once unpacked.
    pub bytes: u64,
}

/// One file to extract: where it is and where it goes.
struct Job {
    archive: Arc<Opened>,
    node: u32,
    dest: PathBuf,
    /// Its path as the UI writes it, for what's reported.
    path: String,
}

/// Extracts files and folders from archives into a new staging folder, keeping their folders, for Windows' file engine
/// to copy from, for the other pane or for other apps as `purpose` says. Reports progress, and stops when the tab
/// `lane` cancels. Files that can't be extracted (encrypted, damaged…) are left out and reported, and it fails when
/// nothing could be.
///
/// # Errors
///
/// When a path isn't in an archive, the files don't fit on the drive, nothing could be extracted, or the tab cancels.
pub async fn archive_stage(
    paths: Vec<String>,
    purpose: StagePurpose,
    lane: String,
    on_progress: Channel<StageProgress>,
) -> Result<Staged, Error> {
    in_lane(lane, move |cancel| Ok(stage(&paths, purpose, cancel, &on_progress)?)).await
}

/// Runs `work` with a Cancel of its own for the tab `lane` (`cancel_archive_stage`); a newer run in
/// the tab cancels it.
///
/// # Errors
///
/// Any error from `work`, or when its task fails.
pub(super) async fn in_lane<T: Send + 'static>(
    lane: String,
    work: impl FnOnce(&AtomicBool) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let cancel = Arc::new(AtomicBool::new(false));
    let previous = state().stages.insert(lane.clone(), cancel.clone());
    if let Some(previous) = previous {
        previous.store(true, Ordering::SeqCst);
    }
    let ours = cancel.clone();
    let result = spawn_blocking(move || work(&cancel)).await;
    // Unless a newer run in the tab took its place (its Cancel must keep working).
    let mut guard = state();
    if guard
        .stages
        .get(&lane)
        .is_some_and(|current| Arc::ptr_eq(current, &ours))
    {
        guard.stages.remove(&lane);
    }
    result?
}

/// Compresses `paths` (files and folders on disk) into a new archive of `format` in `folder` named `name`, numbered
/// like Explorer's if it's taken ("photos (2).zip"), with progress. Cancel (the tab `lane`) or a failure leaves nothing
/// behind, and files that can't be read are left out and reported. The archive is `paths[0]` of what comes back.
///
/// # Errors
///
/// When `folder` or a path is inside an archive, a tar is given a password, the new archive can't be made, nothing
/// could be read, or the tab cancels.
pub async fn archive_compress(
    paths: Vec<String>,
    folder: String,
    name: String,
    lane: String,
    format: CompressFormat,
    password: Option<String>,
    on_progress: Channel<StageProgress>,
) -> Result<Staged, Error> {
    if is_read_only(&folder) || paths.iter().any(|p| is_inside(p)) {
        return Err(fsx::Error::ReadOnlyArchive.into());
    }
    if password.is_some() && !format.can_have_password() {
        return Err(Error::TarPassword);
    }
    in_lane(lane, move |cancel| {
        let zip = fsx::create_numbered(&folder, &name, fsx::NewItem::File)?;
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        match compress::compress_as(
            &paths,
            Path::new(&zip),
            format,
            password.as_deref(),
            cancel,
            &|done, total| {
                let _ = on_progress.send(StageProgress { done, total });
            },
        ) {
            Ok((bytes, skipped)) => Ok(Staged {
                folder,
                paths: vec![zip],
                skipped,
                bytes,
            }),
            Err(e) => {
                fsx::tidy(std::fs::remove_file(&zip));
                Err(e.into())
            }
        }
    })
    .await
}

/// Adds `paths` (files and folders on disk) at the top of the zip or 7z `archive` for Pack archive, numbering a name
/// already there ("report (2).pdf") and reporting progress. The new archive is written next to it and takes its place
/// only once it reads back as written, so Cancel (the tab `lane`) or a failure leaves the archive as it was. Files
/// that can't be read are left out and reported. The archive is `paths[0]` of what comes back.
///
/// # Errors
///
/// When the archive can't be added to (see [`AddError`](super::AddError)) or read, a path is inside another archive,
/// nothing could be read, the new archive can't be written or take the old one's place, or the tab cancels.
pub async fn archive_add(
    paths: Vec<PathBuf>,
    archive: PathBuf,
    lane: String,
    on_progress: Channel<StageProgress>,
) -> Result<Staged, Error> {
    in_lane(lane, move |cancel| {
        let (bytes, skipped) = add::add_to(&paths, &archive, cancel, &|done, total| {
            let _ = on_progress.send(StageProgress { done, total });
        })?;
        // The window takes paths as text.
        Ok(Staged {
            folder: into_text(archive.parent().unwrap_or(&archive)),
            paths: vec![into_text(&archive)],
            skipped,
            bytes,
        })
    })
    .await
}

/// Where [`archive_extract_beside`] puts what is in an archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExtractTo {
    /// Extract Here: next to the archive, as it is in there. What has a name that is taken is numbered, so nothing is
    /// written over.
    Here,
    /// Extract Folder: in a new folder next to the archive named after it, as Explorer's Extract All does ("photos" for
    /// photos.zip or photos.tar.gz, numbered if taken). An archive that holds nothing but one folder of that name comes
    /// out as that folder, not as a folder in a folder.
    Folder,
}

/// Extracts a whole archive on disk next to it, as `to` says, with the same limits and checks as every extraction, and
/// progress. Cancel (the tab `lane`) or a failure leaves nothing behind; files that can't be extracted are left out and
/// reported. What it made is `paths` of what comes back: the folder, or each item that was at the top of the archive.
///
/// # Errors
///
/// When `path` isn't an archive Glint reads or is empty, something can't be made next to it, nothing could be extracted,
/// or the tab cancels.
pub async fn archive_extract_beside(
    path: String,
    to: ExtractTo,
    lane: String,
    on_progress: Channel<StageProgress>,
) -> Result<Staged, Error> {
    in_lane(lane, move |cancel| extract_beside(&path, to, cancel, &on_progress)).await
}

/// The work of [`archive_extract_beside`].
///
/// # Errors
///
/// As [`archive_extract_beside`]'s, with `cancel` for the tab's.
pub(crate) fn extract_beside(
    path: &str,
    to: ExtractTo,
    cancel: &AtomicBool,
    on_progress: &Channel<StageProgress>,
) -> Result<Staged, Error> {
    // Made from text, so each part is text too.
    let archive = Path::new(path);
    let (Some(parent), Some(stem)) = (
        archive.parent().and_then(Path::to_str),
        archive.file_stem().and_then(OsStr::to_str),
    ) else {
        return Err(Failure::NotFound.into());
    };
    let spot = spot(path).ok_or(Failure::NotFound)??;
    let tree = &spot.archive.tree;
    let tops: Vec<Top> = tree
        .node(spot.node)
        .children
        .iter()
        .map(|&child| tree.node(child))
        .map(|held| Top {
            path: format!("{path}\\{}", held.name),
            name: &held.name,
            dir: held.dir,
        })
        .collect();
    match to {
        ExtractTo::Here => extract_tops(parent, &tops, cancel, on_progress),
        ExtractTo::Folder => extract_folder(parent, without_tar(stem), &tops, cancel, on_progress),
    }
}

/// An item at the top of an archive.
struct Top<'a> {
    /// Its path as the window writes it, through the archive.
    path: String,
    name: &'a str,
    dir: bool,
}

/// Extracts `tops` into the new folder `name` in `parent` ([`ExtractTo::Folder`]).
///
/// # Errors
///
/// As [`archive_extract_beside`]'s.
fn extract_folder(
    parent: &str,
    name: &str,
    tops: &[Top<'_>],
    cancel: &AtomicBool,
    on_progress: &Channel<StageProgress>,
) -> Result<Staged, Error> {
    // A folder around the one it holds would say the same twice.
    let is_that_folder = matches!(tops, [only] if only.dir && is_named_after(name, only.name));
    let paths: Vec<String> = tops.iter().map(|top| top.path.clone()).collect();
    let folder = fsx::create_numbered(parent, name, fsx::NewItem::Folder)?;
    let made = name_of(&folder);
    match guarded(|| {
        if is_that_folder {
            stage_into(Path::new(parent), &paths, Some(&[made]), 0, cancel, on_progress)
        } else {
            stage_into(Path::new(&folder), &paths, None, 0, cancel, on_progress)
        }
    }) {
        Ok(staged) if !staged.paths.is_empty() => Ok(Staged {
            paths: vec![folder.clone()],
            folder,
            ..staged
        }),
        // Nothing in it: a file that failed made `stage_into` fail with why.
        other => {
            fsx::tidy(std::fs::remove_dir_all(&folder));
            Err(other.map_or_else(Error::from, |_| Error::Empty))
        }
    }
}

/// Extracts `tops` into `parent` itself ([`ExtractTo::Here`]), each under its name or, where that is taken, numbered.
///
/// # Errors
///
/// As [`archive_extract_beside`]'s.
fn extract_tops(
    parent: &str,
    tops: &[Top<'_>],
    cancel: &AtomicBool,
    on_progress: &Channel<StageProgress>,
) -> Result<Staged, Error> {
    // Each name is taken first, by an empty file or folder that nobody else made, and filled then.
    let mut made = Made(Vec::with_capacity(tops.len()));
    for top in tops {
        if cancel.load(Ordering::Relaxed) {
            return Err(Failure::Cancelled.into());
        }
        let kind = if top.dir {
            fsx::NewItem::Folder
        } else {
            fsx::NewItem::File
        };
        made.0.push((fsx::create_numbered(parent, top.name, kind)?, top.dir));
    }
    let paths: Vec<String> = tops.iter().map(|top| top.path.clone()).collect();
    let names: Vec<String> = made.0.iter().map(|(path, _)| name_of(path)).collect();
    let staged = guarded(|| stage_into(Path::new(parent), &paths, Some(&names), 0, cancel, on_progress))?;
    // The place of a file that couldn't be extracted is empty still.
    let missed: std::collections::HashSet<&str> = staged.skipped.iter().map(|skipped| &*skipped.path).collect();
    let (out, empty) = std::mem::take(&mut made.0)
        .into_iter()
        .zip(tops)
        .partition::<Vec<_>, _>(|((_, dir), top)| *dir || !missed.contains(&*top.path));
    made.0.extend(empty.into_iter().map(|(made, _)| made));
    let paths: Vec<String> = out.into_iter().map(|((path, _), _)| path).collect();
    if paths.is_empty() {
        return Err(Error::Empty);
    }
    Ok(Staged { paths, ..staged })
}

/// What [`extract_tops`] made, and whether each is a folder. What is in it still when it goes is deleted.
struct Made(Vec<(String, bool)>);

impl Drop for Made {
    fn drop(&mut self) {
        for (path, dir) in &self.0 {
            fsx::tidy(if *dir {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            });
        }
    }
}

/// The name at the end of `path`, which was made from text.
fn name_of(path: &str) -> String {
    let name = Path::new(path).file_name().and_then(OsStr::to_str);
    name.map(str::to_owned).unwrap_or_default()
}

/// Whether an archive called `name` has the name of the folder `held` in it. A browser numbers what is downloaded again.
fn is_named_after(name: &str, held: &str) -> bool {
    let held = held.to_lowercase();
    [Some(name), without_number(name)]
        .into_iter()
        .flatten()
        .any(|name| name.to_lowercase() == held)
}

/// A compressed tar's name without its ".tar" ("photos" for the "photos.tar" of photos.tar.gz).
fn without_tar(stem: &str) -> &str {
    match stem.split_at_checked(stem.len().saturating_sub(4)) {
        Some((name, end)) if !name.is_empty() && end.eq_ignore_ascii_case(".tar") => name,
        _ => stem,
    }
}

/// Extracts `paths` into a new folder for the copy engine to take from, one of this run's for a copy made in Glint or
/// one that outlasts the run for other apps. The folder is removed again unless something was extracted.
///
/// # Errors
///
/// When a path isn't in an archive, the files don't fit on the drive, nothing could be extracted, or `cancel` is set.
pub(super) fn stage(
    paths: &[String],
    purpose: StagePurpose,
    cancel: &AtomicBool,
    progress: &Channel<StageProgress>,
) -> Result<Staged, Failure> {
    let folder = match purpose {
        StagePurpose::Copy => extract::new_folder(Extraction::Copy)?,
        StagePurpose::Out | StagePurpose::Program => {
            // Older copies handed over (an hour or more ago) that aren't on the clipboard go now.
            extract::sweep_out(Duration::from_secs(3600));
            extract::new_out_folder()?
        }
    };
    let result = guarded(|| {
        let staged = stage_into(&folder, paths, None, extract::SPACE_MARGIN, cancel, progress)?;
        if purpose == StagePurpose::Program {
            for copy in &staged.paths {
                extract::make_read_only(Path::new(copy))?;
            }
        }
        Ok(staged)
    });
    if !matches!(&result, Ok(staged) if !staged.paths.is_empty()) {
        extract::remove_tree(&folder);
    }
    match result {
        // Nothing asked for is there: a file that failed made `stage_into` fail with why.
        Ok(staged) if staged.paths.is_empty() => Err(Failure::NotFound),
        other => other,
    }
}

/// The files to extract for `paths`, each with where it goes below `folder`, and the paths that
/// land in `folder` (one per path asked for).
///
/// # Errors
///
/// When a path isn't in an archive, or a folder can't be made.
fn plan_jobs(folder: &Path, paths: &[String], named: Option<&[String]>) -> Result<(Vec<Job>, Vec<String>), Failure> {
    let mut jobs = Vec::new();
    let mut staged = Vec::new();
    let mut used = std::collections::HashSet::new();
    for (k, path) in paths.iter().enumerate() {
        let spot = spot(path).ok_or(Failure::NotFound)??;
        let given = named.and_then(|names| names.get(k));
        let top = given.map_or_else(|| spot.node().name.to_string(), Clone::clone);
        // Two of the same name (search results from different folders) each get a folder of their own.
        let dest_top = if used.insert(top.to_lowercase()) {
            extract::inside(folder, &[&top])?
        } else {
            extract::inside(folder, &[&k.to_string(), &top])?
        };
        if spot.node().dir {
            for f in spot.archive.tree.folders_under(spot.node) {
                std::fs::create_dir_all(dest_top.join(relative(&spot.archive.tree, spot.node, f)))?;
            }
        }
        for file in spot.archive.tree.files_under(spot.node) {
            let rel = relative(&spot.archive.tree, spot.node, file);
            let parts: Vec<&str> = rel.split('\\').filter(|p| !p.is_empty()).collect();
            let dest = if parts.is_empty() {
                dest_top.clone()
            } else {
                extract::inside(&dest_top, &parts)?
            };
            let shown = if rel.is_empty() {
                path.clone()
            } else {
                format!("{}\\{rel}", path.trim_end_matches('\\'))
            };
            jobs.push(Job {
                archive: spot.archive.clone(),
                node: file,
                dest,
                path: shown,
            });
        }
        // The window takes the copies as text.
        staged.push(into_text(dest_top));
    }
    Ok((jobs, staged))
}

/// Takes out the jobs that can't be extracted at all, and reports them in `missed` without trying.
fn drop_unextractable(jobs: &mut Vec<Job>, missed: &mut Vec<(String, Failure)>) {
    jobs.retain(|job| {
        let n = job.archive.tree.node(job.node);
        let item = n.item as ItemIndex;
        let problem = job
            .archive
            .source
            .problem(item)
            .map_or_else(|| check_ratio(&job.archive.source, item, n.size), Err);
        match problem {
            Err(e) => {
                missed.push((job.path.clone(), e));
                false
            }
            Ok(()) => true,
        }
    });
}

/// The bytes to decompress for `jobs`: in a solid 7z block, what's read through to reach a file too.
fn work_of(jobs: &[Job]) -> u64 {
    let mut reach: HashMap<(String, usize), u64> = HashMap::new();
    let mut total = 0u64;
    for job in jobs {
        let n = job.archive.tree.node(job.node);
        let item = n.item as ItemIndex;
        match job.archive.source.block_of(item) {
            Some(b) => {
                let end = job.archive.source.cost(item, n.size);
                let at = reach.entry((job.archive.path.to_lowercase(), b)).or_default();
                *at = (*at).max(end);
            }
            None => total = total.saturating_add(n.size),
        }
    }
    total.saturating_add(reach.values().fold(0u64, |sum, &n| sum.saturating_add(n)))
}

/// Tells `progress` how far a staging of `total` bytes is, a few times a second, or nothing when the total isn't known. What
/// it gives back takes each piece as it is written, and says whether to go on: not once `cancel` is set.
pub(super) fn counted<'a>(
    total: u64,
    cancel: &'a AtomicBool,
    progress: &'a Channel<StageProgress>,
) -> impl Fn(u64) -> bool + 'a {
    let done = std::cell::Cell::new(0u64);
    let last = std::cell::Cell::new(Instant::now());
    let tell = move |done| {
        if total > 0 {
            let _ = progress.send(StageProgress { done, total });
        }
    };
    tell(0);
    move |n| {
        done.set(done.get() + n);
        if last.get().elapsed() >= Duration::from_millis(100) {
            last.set(Instant::now());
            tell(done.get());
        }
        !cancel.load(Ordering::Relaxed)
    }
}

/// Extracts `jobs` into `folder`, archive by archive (a selection can come from search results in nested
/// archives), reports what failed in `missed`, and sends progress against `total` bytes. What comes out of an archive
/// from the internet is marked as from there too.
///
/// # Errors
///
/// `Failure::Cancelled` when `cancel` is set.
fn extract_jobs(
    folder: &Path,
    jobs: &[Job],
    total: u64,
    cancel: &AtomicBool,
    progress: &Channel<StageProgress>,
    missed: &mut Vec<(String, Failure)>,
) -> Result<(), Failure> {
    let tick = counted(total, cancel, progress);
    let mut by_archive: Vec<(Arc<Opened>, Vec<&Job>)> = Vec::new();
    for job in jobs {
        match by_archive.iter_mut().find(|(a, _)| Arc::ptr_eq(a, &job.archive)) {
            Some((_, jobs_of)) => jobs_of.push(job),
            None => by_archive.push((job.archive.clone(), vec![job])),
        }
    }
    // Asked once, not for each file. A drive that can't be asked may keep them.
    let keeps_marks = keeps_streams(folder).unwrap_or(true);
    for (archive, its_jobs) in by_archive {
        let mark = keeps_marks
            .then(|| DownloadMark::on(Path::new(&archive.outer)))
            .flatten();
        let by_item: HashMap<ItemIndex, &Job> = its_jobs
            .iter()
            .map(|j| (archive.tree.node(j.node).item as ItemIndex, *j))
            .collect();
        let items: Vec<ItemIndex> = by_item.keys().copied().collect();
        let mut failures = Vec::new();
        let failed = archive.source.read_each(
            &archive.file,
            &items,
            &mut |item, reader| {
                // `read_each` gives only the items asked for, which are the keys of `by_item`.
                let Some(&job) = by_item.get(&item) else {
                    return true;
                };
                let n = archive.tree.node(job.node);
                let entry = extract::Entry {
                    size: Some(n.size),
                    modified: n.modified,
                    mark: mark.as_ref(),
                    read_only: false,
                };
                match extract::write_entry(reader, &job.dest, entry, &mut |n| tick(n)) {
                    Ok(()) => true,
                    Err(Failure::Cancelled) => false,
                    Err(e) => {
                        failures.push((item, e));
                        true
                    }
                }
            },
            &mut |n| tick(n),
        );
        if cancel.load(Ordering::Relaxed) {
            return Err(Failure::Cancelled);
        }
        for (item, e) in failures.into_iter().chain(failed) {
            if let Some(job) = by_item.get(&item) {
                missed.push((job.path.clone(), e));
            }
        }
    }
    let _ = progress.send(StageProgress { done: total, total });
    Ok(())
}

/// Extracts `paths` into `folder`, each by its own name, or by the one in its place of `named` (the free names that
/// [`archive_extract_beside`] found). `margin` is the space left free there.
///
/// # Errors
///
/// When a path isn't in an archive, the files don't fit on the drive, or `cancel` is set. When every file failed, or
/// every item asked for, with why the first file failed.
fn stage_into(
    folder: &Path,
    paths: &[String],
    named: Option<&[String]>,
    margin: u64,
    cancel: &AtomicBool,
    progress: &Channel<StageProgress>,
) -> Result<Staged, Failure> {
    let (mut jobs, mut staged) = plan_jobs(folder, paths, named)?;
    let files = jobs.len();
    let mut missed = Vec::new();
    drop_unextractable(&mut jobs, &mut missed);
    let bytes = jobs
        .iter()
        .fold(0u64, |total, j| total.saturating_add(j.archive.tree.node(j.node).size));
    extract::check_space(folder, bytes, margin)?;
    extract_jobs(folder, &jobs, work_of(&jobs), cancel, progress, &mut missed)?;
    // An item asked for whose files all failed isn't there to copy.
    staged.retain(|p| Path::new(p).exists());
    // Nothing to copy when every file failed (empty folders alone are worth copying).
    if !missed.is_empty() && (missed.len() >= files || staged.is_empty()) {
        return Err(missed.swap_remove(0).1);
    }
    let skipped = missed
        .into_iter()
        .map(|(path, failure)| Skipped {
            path,
            reason: failure.to_string(),
        })
        .collect();
    Ok(Staged {
        // The window takes the folder as text.
        folder: into_text(folder),
        paths: staged,
        skipped,
        bytes,
    })
}

/// The path of `node` below `top`, "\" between folders ("" for `top` itself).
fn relative(tree: &Tree, top: u32, mut node: u32) -> String {
    let mut parts = Vec::new();
    while node != top && node != ROOT {
        parts.push(&*tree.node(node).name);
        node = tree.node(node).parent;
    }
    parts.reverse();
    parts.join("\\")
}

/// Stops the tab's running copy out of an archive.
pub fn cancel_archive_stage(lane: &str) {
    if let Some(cancel) = state().stages.get(lane) {
        cancel.store(true, Ordering::SeqCst);
    }
}

/// Deletes a staging folder once Windows' file engine has copied what's in it.
///
/// # Errors
///
/// `Error::NotExtracted` when `folder` isn't one Glint extracted to.
pub async fn archive_unstage(folder: PathBuf) -> Result<(), Error> {
    spawn_blocking(move || {
        if !extract::is_ours(&folder) {
            return Err(Error::NotExtracted);
        }
        extract::remove_tree(&folder);
        Ok(())
    })
    .await?
}
