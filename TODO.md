# To do

In this order:

1. **Retouching and drawing.** Red eyes, cloning and healing, text, arrows and shapes, size of the canvas.
2. **Automatic updates.** Svif looks for a new version by itself and offers to install it. It has to be possible to turn it
   off, and the privacy notes in the README and the user guide have to change with it.
3. **Homebrew.** `brew install --cask xnovakm4/tap/svif` from an own tap, updated by `scripts/release.sh`. Homebrew installs to
   `/Applications` and Svif to `~/Applications`, so there must not be two copies after an update.
