# Library, ratings and the grid

## With or without the Library

**Settings › Photographs › Use the Library** is on at first. Turned off, Negs
opens one folder at a time: the empty screen opens a photograph or a folder,
the column beside the grid lists only the disks' folders, and there is no
import. The grid, Loupe, sorting, filters, ratings and flags work the same.

Turning it off shows the selected photograph in its own folder. No file is
moved, and Negs remembers what was imported for when it's turned on again.
The setting waits for an import, a move or a crop to finish.

## Import photographs

Choose **Import…** in the Library sidebar, then **Choose Folders…** or
**Choose Files…**. Drop folders or several files to review them here. On
the empty screen, dropping one photograph opens it in the editor.

- **Include subfolders** searches the whole folder tree.
- **New** shows available files. **All** also shows duplicates, dimmed.
  Paths already in the Library are always skipped. **Skip likely duplicates**
  also checks the file name, byte count and modification time. Photographs
  that Negs renamed are compared by the name they had on their card.
- Hidden files and system folders on a card or drive are left out.
- Click to toggle a file. Shift-click checks or unchecks a range. Use the
  arrow keys to move, Space to toggle, Return to confirm and Esc to cancel.
- **Add** leaves the photographs in place. **Copy** puts them in the chosen
  folder, optionally under `YYYY/YYYY-MM-DD`. The date comes from EXIF
  where available, otherwise from the file modification time.
- Copy checks file sizes and adds a number to avoid existing names.
  A RAW and its checked camera JPEG share a base name. Their `.negs`
  files go with them. Cancel finishes the current group and keeps the
  completed photographs in the Library.
- With sidecars enabled, **Apply During Import** sets a rating, flag or
  preset on the new photographs. **Last Import** shows that batch.

**File Naming** in Copy accepts `{name}`, `{date}`, `{seq}` and `{text}`, and
the parts of the date and time: `{YYYY}`, `{MM}`, `{DD}`, `{hh}`, `{mm}` and
`{ss}`. `{MM}` is the month and `{mm}` the minutes. The **i** lists them all.
For example, `{text}-{seq}` with *Day*, a start of 7 and three digits gives
`Day-007.DNG`. The extension is appended automatically. Click **Extension**
to change its case. Characters and names that Windows refuses, such as `:`
or `NUL`, are refused on every system. **Next** cycles through saved
templates. The next import remembers the settings.

## Remove, locate and rename

Negs remembers paths in `imports.json` in the settings folder. At launch it
returns to the last grid and folder selection or the photograph being edited.

- Right-click a selection and choose **Remove from Library…** (Shift-Delete).
  To remove a folder tree or the latest batch, right-click it in the
  sidebar. The files and their edits stay on disk. **Move to Trash** also
  removes the files.
- A folder whose drive is disconnected stays in the sidebar, dimmed. If the
  drive has another name or letter, or the folder moved, right-click it and
  choose **Locate Folder…**. Negs matches every missing photograph in it and
  its subfolders by relative path, and says how many it found. Ratings and
  edits come along in the `.negs` files.
- When single originals are missing from a folder that is there, the
  sidebar lists them. **Locate…** points to a file's new place, **Remove…**
  forgets it and **Next** goes to the next one.
- **Rename Photographs…** (F2) changes the selected originals on disk.
  It uses the Copy naming controls. On volumes without hard links, Negs
  requests an exclusive rename. If the volume also lacks that operation,
  Negs creates and verifies a copy before removing the old name. This
  requires enough free space for the selection and its sidecars.
  Use **Undo Rename** in the sidebar before the next Library membership
  change or quitting.

## Move photographs to another folder

Drag the selected photographs onto a folder in the **Library** tab, or
right-click them and choose **Move to Folder…** for a folder that isn't there
yet. The
originals move on disk, with their `.negs` files and the other half of a
RAW+JPEG pair. A name already taken in the folder gets a number. To another
drive, Negs copies each file, checks the copy byte for byte and only then
removes the originals. **Cancel** in the sidebar, or quitting, puts
everything back. Ratings and edits wait until the move is done.
**Undo Move** works as Undo Rename does.

## Choose folders and filter

The column beside the grid has two tabs. **Library** lists the folders of the
photographs you imported. **Folders** lists the folders on your disks: one
opens there on its own, without importing it. Drag the column's edge to
change its width; ⇧F switches tabs, or hides the column in a folder opened on
its own.

Click a folder to see its photographs and those in its subfolders.
⌘-click (Ctrl-click on Windows and Linux) to add or remove a folder,
or Shift-click to select a range. Selecting a parent and its child shows
each photograph once. Folder counts include available originals, with
paired RAW and JPEG files counted together. The arrow folds a branch.

The filter bar below the grid applies to the selected folders. Choose a
flag, a minimum star rating or **Unrated**, and **Edited** or **Unedited**.
Click an active choice again to turn it off. **Reset** clears the filters
and keeps the folders selected. **All Photographs** widens the search to
the whole Library with the current filters still in effect. The bar, menu
and film strip share one filter.

**Search** at the top of the sidebar (⌘F, Ctrl+F) finds photographs by file
name, folder name, camera, lens and date (`2026-12`). Every word has to match.
Click the underlined word in **Showing all** above the grid to filter by
**Camera** or **Lens**.

Cameras and lenses are read from the files the first time
they're needed, in the background, and kept in the cache folder.

**File › Open** still browses a single folder directly. In the grid, choose
**Import this folder…** to add it, or **All Photographs** to return to a
saved Library. **Move to Trash** acts on the files themselves.

## Ratings and edits

Each photograph remembers its own rating, flag and edits in a small
file beside it, `IMG_0412.CR3.negs`, written only once you rate, flag or edit
it ([format](sidecar-format.md)). Turn this off in Settings with *Save ratings
and edits next to photos*.

Stars (0–5) and flags (pick, reject) are independent: a photograph can be a
four-star reject. The keys work as in Lightroom and Capture One, and never
while you're typing in a field.

| Action | Key | Menu |
| --- | --- | --- |
| Rate 1–5 stars | 1–5 | Photo › Rating |
| Clear the rating | 0 | Photo › Rating › None |
| Raise / lower the rating | ] / [ | Photo › Rating |
| Pick | P | Photo › Flag › Pick |
| Reject | X | Photo › Flag › Reject |
| Unflag | U | Photo › Flag › Unflagged |

In the edit view a key rates the photograph you're editing, and a brief note
over it says what changed. In the grid it rates every selected photograph.
The stars and flags at the top right of the grid do the same.
Photo › Advance After Rating moves on to the next photograph after each key.

Thumbnails show the stars at the bottom, a flag or ✕ at the top left, and a
sliders mark at the top right once a photograph has edits. Rejects are greyed.

Every photograph shows as developed, as Lightroom shows its own renders: an
edited one with its edits (cropped, turned and inside its border, as in the edit
view), one you haven't edited as opening it would, with the film and paper of
Settings › New photographs. The open photograph's thumbnail is made from the
preview on screen when you leave it for another photograph or the grid, so it
costs no extra render. The rest of the folder is developed in the background one
at a time, those on screen first, and Negs waits while you edit. A pasted Match
camera brightness is solved then too, from the whole photograph, and stored, as
opening it would. An unedited photograph's match is solved on the small read the
thumbnail needs and stored nowhere. Thumbnails read only as much of a RAW as they
need, except to solve a match that's stored: about 0.43 s each for a 24 MP NEF
on an M1 Pro, half of it the match, and two at a time, each in a helper of its
own, on a Mac with 8 cores and 16 GB or more (see [Large folders](#large-folders)). On battery
they're developed as on mains power, since each is made once and kept. In Low Power
Mode only those on screen are developed, one at a time, and the rest of the folder
waits until it's turned off. A new default film or paper, or turning the match for new
photographs on or off, develops the unedited photographs again; edited ones stay.
Until a thumbnail is ready the camera's preview shows. Thumbnails are kept in
`~/Library/Caches` (up to 1 GB, the least recently used go first) and are safe to
delete: Settings › Empty Thumbnail Cache shows their size and removes them, and
the open folder's are developed again in the background. They're about 48 KB each (Z 6 NEFs with the default film, grain and
halation: 17–92 KB, 72 KB for nine in ten), so 1 GB holds about 21,000 and a
folder of 1,000 takes about 50 MB. Past the limit the cache is cut to three
quarters, about 16,000. After a new default film the old unedited thumbnails are
never shown again, so they're the first to go.

The Library doesn't develop photographs to show them. It keeps the camera's picture
of each, 768 px, in `Previews` beside them (some 70 KB each, up to 1 GB of its own,
emptied by the same button): a large JPEG takes a tenth of a second to read, its
preview a few milliseconds. They're made in the background as the Library opens, with
a tiny stand-in in memory for scrolling faster than previews are read.

### Without a film

Settings › New photographs › Film › None (also on the first-run card, as Without
a film) leaves photographs you haven't edited undeveloped: they show the camera's
own preview, large and in the strip and grid. Nothing is decoded or developed for
them and no thumbnail is kept, so a folder is ready at once. Crop, retouching and
the adjustments wait until the photograph has a film. The first film brings its
paper, and a preset or Your negative develops the photograph too. Opening the
film list decodes the photograph once, to show it on each film. Undo and Reset
Edits go back to the camera's preview.

A photograph without a film has no edits, so no sidecar is written for it. Export,
contact sheets and Open in Lightroom leave it out and say how many they left out.
The film and paper chosen before None are kept for when you choose a film again.

## Edits per photograph

Opening a photograph shows its own edits. One you have never edited starts from
the defaults, with the film and paper of Settings › New photographs (until you
choose, the defaults table's Kodak Gold 200 on Portra Endura) and the Image Size
and output colour of the photograph before it. Changing that film or paper
changes the open photograph too while it has no edits of its own, without an
undo step; edited photographs keep theirs, since a sidecar always names its film
and paper. Its Match camera brightness is solved when it opens and
written nowhere beside it; the session keeps the open photograph's, so
relaunching on it doesn't solve it again, unless the file or the settings the
match depends on changed.

| Command | Shortcut | Does |
| --- | --- | --- |
| Copy Edits | ⇧⌘C or ⌘C | Copies the photograph's edits |
| Copy Edits… | ⌥⇧⌘C | The same, after choosing which; the choice is remembered |
| Paste Edits | ⇧⌘V or ⌘V | Applies them to the selected photographs |
| Paste from Previous | ⌥⇧⌘V | Applies the edits of the last photograph you left edited |
| Duplicate | ⌘D | A copy, `IMG_0412.CR3 (2)`, that starts with the photograph's rating, flag and edits and then keeps its own |
| Reset Edits | ⇧⌘R | Back to how an unedited photograph opens; rating and flag stay |

These are in the Photo menu and in the context menu of the film strip and the
grid. ⌘C and ⌘V are Edit › Copy and Paste: in a text field they copy and paste
text, as everywhere. A plain Copy Edits takes the film and paper, Prep, Lab,
the border, Image Size and output colour; not the crop and rotation, nor lens
correction and input interpretation, which belong to each file. Match camera brightness is
solved again for each photograph it's pasted onto, when that photograph opens.
Edits copied from an unedited photograph are none: pasted onto an unedited
photograph they leave it unedited, and onto an edited one they take away its
edits in what was copied, so it's unedited again unless it keeps others, such
as a crop.

In the grid these act on every selected photograph, and so do they in the edit
view while the film strip shows; with the strip hidden, on the open photograph.
The context menu acts on the selected photographs if you click one of them,
otherwise on the one you clicked. A paste, reset or duplicate of several
photographs is one step to undo (⌘Z), even after you've moved on to another
photograph.

A duplicate copies no file: it lives in the photograph's `.negs` file, so it
shows the same photograph developed its own way.

A new photograph also starts with the lens picked by hand for others whose
files name the same one (Prep › Lens; see "Picking a lens" in
`lens-corrections-plan.md`). Its thumbnail waits for its lens's name, read on a
thread once a pick is remembered.

## Deleting

| Action | Key | Menu |
| --- | --- | --- |
| Move to the Trash, after asking | ⌫ | Photo › Move to Trash… |
| Move to the Trash at once | ⌘⌫ | Photo › Move to Trash (hold ⌘) |
| Delete every rejected photograph, after asking | | Photo › Delete Rejected Photographs… |

In the grid these act on every selected photograph; in the edit view on the
open one only, as the rating keys do. A photograph that has duplicates keeps
its file while any of them stays: deleting the photograph removes its rating
and edits from the `.negs` file, and its first duplicate takes its place and
name. A duplicate on its own is removed from the `.negs` file, and the
photograph stays. Only a photograph deleted together with all its duplicates
goes to the Trash, with its `.negs` file. Deleting
`IMG_0412.JPG` leaves `IMG_0412.CR3` alone. The next photograph becomes
current.

Undo (⌘Z) puts everything back, files and `.negs` files from the Trash. On a
volume without a Trash, such as some network shares, Negs always asks first,
because the files are deleted for good.

## Exporting several photographs

In the grid, Export (⇧⌘E, or the toolbar's Export) acts on the selection: the
menu reads *Export 12 Photographs…*. Choose a folder, the format, engine, size,
colour space and quality as for a single export, and two more rows:

| Row | Choices |
| --- | --- |
| File Name | Name_Film (`IMG_0412_kodak_gold_200.jpeg`, as a single export suggests), Name, or your own text with `{name}` and `{film}` |
| If a File Exists | Add a Number (`IMG_0412_kodak_gold_200 2.jpeg`), Replace, Skip |

A duplicate's number follows the name: `IMG_0412 (2)_kodak_gold_200.jpeg`. Two
photographs of the batch that would get the same name, such as a RAW+JPEG pair,
are numbered too. One photograph selected exports alone: the open one exactly
as from the edit view, another through the same Save dialog.

Each photograph exports with its own edits as they were when you chose Export,
so editing meanwhile changes nothing queued, and each file is the same, byte for
byte, as exporting that photograph alone. A photograph you never edited
exports as opening it would show it: the defaults, with the default film and
paper and the open photograph's image size and output colour. If that includes *Match camera
brightness*, it's solved just before the photograph exports. Photographs are
exported one at a time, in the background, while you keep working, and the Mac
doesn't sleep while idle meanwhile.

While a batch runs, the Export button shows a ring that fills as it goes. Click
it for the progress, any failures with their reason, and Cancel, Retry Failed
and Show in Finder. A photograph that fails doesn't stop the others; a batch
that ended with failures shows a warning on the button until you've looked. A
notification says when a batch finishes while Negs is in the background.

Quitting during a batch asks first. The next time Negs opens, it offers to
export the rest.

Every export, single or batch, carries the photograph's rating as `xmp:Rating`
(1 to 5 stars, or −1 for a reject, as Lightroom writes it), which Bridge, Photo
Mechanic, digiKam and Windows Explorer read. An unrated photograph's file gets
none. Picks have no standard field. Adding it never changes the pixels.

## RAW or camera JPEG

A RAW and the JPEG the camera wrote beside it are one photograph in the grid.
It exports as one of them, or as both:

| Kept | Lit in the badge | Exports |
| --- | --- | --- |
| RAW | RAW | The RAW, developed |
| JPEG | JPG | The camera's JPEG, without a film |
| Both | RAW and JPG | Both |

A photograph with both files has a badge in two halves, RAW and JPG. Click the
half you want to keep, or the lit one for the other. In a folder that mixes
them, a photograph with one file says RAW or JPG, and there is nothing to click.

Until you choose, a pair is its JPEG, and its RAW once you edit it. Turn off
Settings › Photographs › *Use the JPEG until a photo is edited* to keep the RAW
from the start. To choose for the whole selection, use RAW · JPEG · Both over
the grid or in Loupe, or the Photo menu; J switches between the two. Editing a
photograph kept as its JPEG makes it the RAW again. The choice is kept in its
`.negs` file, and ⌘Z takes it back.

C, with a pair selected, shows its RAW and JPEG side by side in Loupe, at the
same zoom; C again or Esc ends it. The RAW is developed for this, which takes a
moment.

In file names the `{film}` of a camera JPEG is `camera`
(`IMG_0412_camera.jpeg`). Named without the film, its name ends in `_camera`
only beside its RAW's.

At full size, in JPEG, the camera's file is copied as it is, with the rating
added and any turn applied. Another size or format is made from it. Crops and
other edits are the RAW's alone. Contact sheets and Lightroom always get the
RAW, and Export in the editor writes the photograph as it is shown there.

## Filtering

The Filter button in the toolbar shows only some photographs, in the film strip
and the grid alike: by rating (at least so many stars, or unrated only), by
flag (picks, unflagged, rejected; several at once) and edited only. Its icon is
filled while a filter is on. Clear it from the same menu or with ⌥⌘L.

A photograph you rate out of the filter stays until you move on, so rating a
run of photographs never makes the selection jump.

## Sorting

The film strip and the grid show photographs by name, by the date each was
taken or by rating, from either end; in the Library also folder by folder,
which is how it starts. Click the word for it in the sentence over the grid
("by name", "oldest first"), or use View › Sort By. The order is kept for
every folder. Rating a photograph doesn't move it: choose the rating order
again to sort by the new ratings.

The date is the camera's (EXIF), read from the first kilobytes of each file. A
photograph without one, such as most scans, goes by the date its file was last
changed. Photographs taken at the same time go by name.

## The grid

Use **Library** and **Photo** in the toolbar to switch between the grid and
the editor. The shortcuts below are for macOS.

| Action | Key |
| --- | --- |
| Show the grid | G, Esc, or double-click the photograph; a zoomed-in one fits the window first (not while cropping) |
| Loupe | Space, E or double-click a thumbnail |
| Zoom at the pointer, in Loupe | Space, Z or click |
| Look around while zoomed in | Drag, or scroll |
| Search | ⌘F |
| Rotate the selected photographs | ⌘R, ⌥⌘R counterclockwise |
| Compare two selected photographs, or a RAW and its JPEG | C |
| Switch between the RAW and its JPEG | J |
| Return to the grid from Loupe | G or Esc |
| Edit the current photograph | Return or **Photo** |
| Larger / smaller thumbnails | ⌘+ / ⌘−, or the Size slider |
| Move | Arrow keys |

Loupe is the large view of the grid, switched with the two icons at the
bottom left. Under the photograph, a strip shows the ones before and after
it. Click one to show it, or scroll the strip to look further. The arrow
keys follow the filtered grid, and F6 (⌥⌘F on the Mac) hides the strip.
Loupe uses a cached develop or an embedded preview. Ratings (0–5), flags (P, X, U) and **Advance After Rating**
work as in the grid. Photographs are read as large as the window shows them;
zooming in reads the current one whole, up to 8192 pixels on its long side,
and zooming out lets it go. Zoom is limited to the available preview pixels.

## Large folders

Measured on 2026-11-09 (ticket 30, phase 8) on an M1 Pro with a 120 Hz display,
on mains power, with the benchmarks in [native-macos-ui.md](https://github.com/noahhaasis/negs/blob/991afa096b2ca26114a4d500b773a15f52ef844a/docs/native-macos-ui.md#validation).
The folders are APFS clones of one 24 MP NEF, 30% of them with a sidecar and
half of those edited, read with a warm file cache.

**Launch** doesn't get slower. Twelve alternating launches of each build
against main's, each reopening the photograph its own last launch left open:

| Photograph | Window and photograph, sorted runs (ms) | Developed preview, median (ms) |
| --- | --- | --- |
| Never edited, alone | main 440–482 or 674–723; library 448–478 or 684–711 | 2466 / 2472 |
| With a sidecar | main 462–482 or 665–721; library 440–484 or 670–728 | 2685 / 2704 |
| In a folder of 1,000 | main 435–476 or 673–710; library 438–471 or 696–727 | 2495 / 2496 |
| In a folder of 5,000 | main 466–478 or 674–709; library 438–480 or 671–705 | 2488 / 2499 |

Launch times fall into two groups a few hundred milliseconds apart in both
builds, so the sorted runs are compared rather than medians. The photograph is
in the window's first frame in every run.

**Stars** (every sidecar's rating in) arrive 840 ms after the process starts
with 1,000 photographs (90 ms after the folder is listed) and 1.25–1.45 s with
5,000 (about 0.5 s after the listing). Applying them is one main-thread pass of
about 45 ms with 5,000, and about 20 ms with 1,000.

**Scrolling the grid** of 5,000 (1400 × 900 window, 7 columns, three runs each;
missed frames at 120 Hz):

| Speed | Ratings only | Edited thumbnails on disk | Edited thumbnails being made |
| --- | --- | --- | --- |
| 600 pt/s | 0–0.1% | 0.2–0.4% | 0.1% |
| 1,500 pt/s | 0% | 1.4–2.1% | 0.1% |
| 4,000 pt/s | 0.4–0.7% | 8.5–10.2% | 1.8–2.5% |

No frame took longer than 26 ms (three refreshes); the main run loop's longest
pass was 42 ms. At 1,500 pt/s and faster the cells show their placeholder while
they pass and fill in within about a second of stopping. Memory goes from about
430 MB to a peak of 555–575 MB while scrolling.

### Every photograph developed

Measured on 2026-11-10 (ticket 35) on the same M1 Pro on mains power, against
main as it was before (`1aa0fb6`). The folders are APFS clones of 109 Z 6 NEFs in
turn (24 MP), with sidecars as above (799 of 5,000 edited, their match solved);
the match for new photographs is on, as it is by default. Each NEF is read 9 or
46 times, so the file cache is warmer than with a real shoot.

**Developing a folder** from an empty cache, while the grid shows:

| Folder | Time | Each | Helper (peak) | App (peak) | On disk |
| --- | --- | --- | --- | --- | --- |
| 1,000 | 9.7 min | 0.58 s | 540 MB | 480 MB | 48 MB |
| 5,000 | 55.5 min | 0.67 s | 550 MB | 470 MB | 240 MB |
| 1,000, now | 4.3 min | 0.26 s | 640 + 520 MB | 460 MB | 48 MB |

An unedited photograph was about half a second: the reduced read and a develop
220 ms, its match 280 ms (the RAW's preview colour space 50 ms, the camera's
preview 35 ms, the placement's trial renders 200 ms), its render 20 ms and
saving it 3 ms. The helper runs at utility priority and gives way to anything
else the Mac is doing, which is why the 5,000, measured with more else
running, came out slower per photograph.

Two changes since (the last row). The decode the match is solved on is no
longer developed, and the preview's colour space is read on a second thread
while the RAW decodes: on 100 photographs, alternating, 485–500 ms each before
and 425–430 after, the same solved match, the helper about 40 MB larger. Then
two helpers at once, on a Mac with at least 8 cores and 16 GB: 422–442 ms each
with one and 237–260 with two (1.7×; they share the GPU), the second helper
490–790 MB at its peak. The editor's own helper is unchanged
(1.1–1.6 GB at its peak in both). Main's background helper, reading edited
photographs whole, peaked at 1.0–1.2 GB.

**Launch** doesn't get slower: 52 alternating launches of each build with each
folder and 12 with a single photograph, window, photograph, preview and settled
times all within the run-to-run spread (each set's window median within 21 ms
of main's, either way). With two helpers, 12 more of each against main: each
folder's window, preview and settled medians within 56 ms, either way.
With every photograph to develop, the background helper waits until the open
photograph's preview is in, and the folder's scan for the next thumbnail runs
off the main thread.

**Scrolling the grid** of 5,000 while its thumbnails are being developed (three
runs each, missed frames at 120 Hz): main develops only the 799 edited ones, from
the whole RAW; every photograph now, from the reduced read.

| Speed | Main | Every photograph |
| --- | --- | --- |
| 600 pt/s | 0–0.2% | 0% |
| 1,500 pt/s | 0–0.2% | 0–0.1% |
| 4,000 pt/s | 1.5–2.1% | 0.5–0.8% |

The app's memory while scrolling is about 25 MB more (a peak of 606–608 MB
against 580–591 MB). With two helpers (three alternating runs each), 4,000 pt/s
missed 0.8–1.7% against 0.4–1.5% with one, and 600 and 1,500 pt/s 0–0.1%; the
main thread's busy passes were the same.

## Selecting

There is always one current photograph (the one the edit view shows, outlined
thickly) and any number of other selected ones (outlined thinly).

| Action | Shortcut |
| --- | --- |
| Select one, make it current | Click |
| Add or remove one | ⌘-click |
| Select a range from the last click | ⇧-click, ⇧← / ⇧→ (⇧↑ / ⇧↓ in the grid) |
| Select all shown | ⌘A |
| Select only the current photograph | ⌥⌘A |
| Rubber-band select | Drag in empty grid space (⌘ or ⇧ adds) |

In the film strip, ← and → open the previous and next photograph once you have
clicked a thumbnail. ⌘- and ⇧-clicks only select, so they never develop each
photograph on the way.
