#!/bin/zsh
# Builds Svif.app and puts it to ~/Applications, always to the same place, so that the system
# can keep the permissions for folders. The default viewer is not changed.
set -euo pipefail
cd "${0:A:h}/.."
scripts/bundle.sh
to=$HOME/Applications/Svif.app
mkdir -p "${to:h}"
if [[ -e $to ]]; then
  found=$(plutil -extract CFBundleIdentifier raw "$to/Contents/Info.plist" 2> /dev/null || true)
  if [[ $found != $(plutil -extract CFBundleIdentifier raw scripts/Info.plist) ]]; then
    print -u2 "$to is another application, nothing was replaced."
    exit 1
  fi
  if pgrep -qf "$to/Contents/MacOS/svif"; then
    print -u2 "Svif is running. Quit it (Cmd+Q) and run the script again."
    exit 1
  fi
  rm -rf "$to"
fi
# Moved, not copied: a second copy would be offered in "Open with" as well.
mv dist/Svif.app "$to"
print "Installed: $to"
