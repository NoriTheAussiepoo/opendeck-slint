set windows-shell := ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]

# List the recipes
default:
    @just --list

# Run a debug build
[working-directory: 'src-tauri']
run *args:
    cargo run -- {{ args }}

# Check formatting, lint and test
[working-directory: 'src-tauri']
check:
    cargo fmt --check
    cargo clippy
    cargo test

# Build a release and pack it into dist/
[windows]
package:
    & ./scripts/package.ps1

# Build a release and pack it into dist/
[unix]
package:
    ./scripts/package.sh

# Build a release and install it for the current user, restarting OpenDeck if it is open
[windows]
install: package
    & ./scripts/install.ps1
