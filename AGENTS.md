## Repository structure

This repo is a collection of individual, self-contained projects (experiments). Each experiment lives in its own top-level folder.

## Branches

Work on a separate branch for each experiment.

## Commits

Do not include session links in commit message trailers.

## README

Whenever you add a new experiment folder, update `README.md` with:

- a short description of the experiment
- a link to its public web page, if it has one

## GitHub Pages

To give an experiment a public web page, put its static files in `<experiment>/site/`, with an `index.html`. Use relative links between them. Pushes to `main` publish it at `https://sisou.github.io/blood-lang-exp/<experiment>/`.

The published site is public even though this repo is private, so only put files in `site/` that anyone may see.
