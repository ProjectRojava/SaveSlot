# SaveSlot website: design

Date: 2026-12-28. Status: approved by the owner on 2026-12-28, for v0.11. Build plan: `docs/superpowers/plans/2026-12-28-website.md`. Replaces the plain mdBook design of the same day.

"Owner" marks what the owner decided. Everything else is a proposal.

## Intent

A static website with a striking landing page in SaveSlot's own style, with animations (owner). It also holds the user documentation, with screenshots, and links to GitHub and the downloads (owner). The tools stay as simple as that allows (owner).

The landing page has one job: a developer who has never heard of SaveSlot understands that it shows the SQL before anything is written, and downloads it.

## Goals

- The visitor tries the promise on the page: edit a value, read the SQL, apply it, and see a conflict refused.
- `docs/user/` stays the only copy of the documentation, readable and searchable on the site.
- A new release updates the site without anyone editing links.
- Landing page and docs look like one site.

## Non-goals

- Docs for several versions side by side, a blog, analytics, a custom domain.
- Hosting the downloads: they stay on GitHub Releases.
- Taking the screenshots. The page needs one of the main window before it goes live; the docs get theirs over time.

## Anti-goals

The rules of the pixel themes hold here too: no glow, scanlines, gradients or bouncing motion, and no game words. The page never claims something the app does not do.

## Approaches

| Approach | Trade-off |
|---|---|
| **Hand-written landing page, mdBook for the docs** (owner) | Full freedom for one page, no Node. The docs need a stylesheet to match. |
| Astro with Starlight | Better for many designed pages. Node dependencies and changes to all 36 docs. |
| mdBook only | Simplest, but cannot give the page the owner wants. |

Two landing pages were mocked up. The owner picked the first, a dark page with a table to try, over one where an edit falls down the page to the database.

## The landing page

The reference is the mockup in `2026-12-28-website-mockup/index.html`. It was a throwaway: the look, layout and behaviour count, the code is written again.

1. **Opening.** Headline, one paragraph, Download and Read the docs. Beside them the logo's database is written in row by row, once. Then the arrow moves between the three discs, and follows the pointer.
2. **Try it.** A small products table. Changed cells turn orange, **Review & apply** shows the SQL in the form the app generates, and **Apply** plays the saving and saved animations. With "Let someone else change the row first" ticked, nothing is applied and the row is marked. It all runs in the page; nothing is sent anywhere.
3. **Choose your database.** Five slots with the supported versions, by mouse, touch or arrow keys, with one true sentence about each.
4. **The app.** A real screenshot and six short feature descriptions.
5. **Download.** Every file of the release by system, `SHA256SUMS`, the unsigned-build warning, and the install page.

Style, all from the brand: deep green `#0F2A24` and `#081A16`, cream `#F6EFD9`, sand `#CDBE93`, orange `#FF6B3D`. Departure Mono for headings, buttons and links, only at multiples of 11 px, where it is sharp. The system font for everything else. 4 px borders with stepped corners.

Rules for the build:

- Plain HTML, CSS and JavaScript: no library, no build tool, no request to another server. The font is a file of its own, with its licence.
- Text, databases and downloads are in the HTML, not written by a script (the mockup does that). Without JavaScript only the opening animation and the table to try are missing.
- With reduced motion the database is there at once and nothing moves by itself.
- Everything works by keyboard, focus is visible, and text has a contrast of at least 4.5:1.
- The mockup's file sizes are left out: they would need updating on every release.

The headline and the texts are drafts for the owner to change.

## The docs

mdBook, under `/docs/`. Colours and fonts are changed with mdBook's `additional-css`, and a small `header.hbs` links back to the landing page. No other mdBook file is replaced, so updates stay easy.

- One light look (cream) and one dark look (the landing page's green); mdBook's other themes are hidden. It follows the reader's system.
- Departure Mono for page titles and section headings only. Body text and code stay in normal fonts.
- Installing SaveSlot is the first page. The sidebar:
  - Getting started: install, interface, connections, coming-from-another-tool
  - Databases: mysql-mariadb, sqlite
  - Browsing: schema-browser, search-and-navigation, data-viewer, data-search, charts, maps
  - Writing SQL: sql-editor, query-parameters, query-history, formatting, inspections, query-performance, run-sql-file, workspaces
  - Changing data: editing-data, transactions, guard-rails
  - Schemas: table-structure, schema-tools, routines
  - Moving data: importing, exporting, extractors, copying, dump-restore, test-data
  - Settings and help: administration, settings, customization, troubleshooting
- Screenshots go in `docs/user/images/`, linked as `images/<name>.png`, which works on GitHub and on the site. Take them against the seeded test database, never a real one.

## Files

```
site/
  landing/   index.html, style.css, page.js
  docs/      book.toml, SUMMARY.md, theme/header.hbs, saveslot.css
scripts/build-site.sh
.github/workflows/site.yml
```

`build-site.sh <version>` puts the finished site in `target/site/`. It copies the landing page, fills in the version, takes the logo, animations and font from where they already are in the repository, and builds the docs from `docs/user/`. Without a version it uses the one in `Cargo.toml`, for previews.

It fails when a page in `docs/user/` is missing from the sidebar, or when a link or image inside the site points to nothing.

## Publishing

- GitHub Pages, at `https://projectrojava.github.io/SaveSlot/`.
- `site.yml` runs when a full release is **published**. `release.yml` only makes a draft, so its tag must not trigger the site: the download links would not work yet. Pre-releases do not update the site.
- It can also be run by hand, for a first launch or a fix between releases. It then takes the site and docs of the chosen branch and the version of the latest release.
- `ci.yml` builds the site on pull requests, without publishing.
- The mdBook version is pinned (0.5.4 is the latest today).

Also in this change: ADR-108 (landing page plus mdBook, and publishing on release), a link to the site in the main README, and a changelog entry.

## Which release

The roadmap already names mdBook for a docs site, and moved it from v0.10 to v0.11 at the freeze (phase 21.1), pending its address. This design settles the address.

It stays in v0.11 (owner), so v0.10 does not wait for it. The site can still go live earlier, by hand, as soon as `site.yml` is on the main branch. The docs it then shows must describe the released version.

## Steps for the owner

In the repository settings on GitHub:

1. Set Pages to publish from GitHub Actions.
2. Allow tags `v*` in the `github-pages` environment, which by default accepts only the main branch.
3. Set the repository's website link.

And one screenshot of the main window, or a yes to taking it against the test database.

## Checks

- The script builds the site with all 36 docs pages, and search finds a term from one of them.
- Leaving a page out of the sidebar, and breaking a link, each make the script fail.
- An image in a docs page shows on the built site.
- The table: an edit, two edits in one row, a value the column cannot hold, a conflict, and starting over.
- The SQL shown has the form of the app's own, compared with the tests in `saveslot-core::edit`.
- Every sentence about a feature or version is checked against the user docs.
- With version 0.9.0, every download link answers.
- Landing page and one long docs page in Safari, Chrome and Firefox, wide and narrow, by keyboard, with reduced motion, and without JavaScript; the docs in light and dark.
- Publishing itself can only be checked after the owner's steps.
