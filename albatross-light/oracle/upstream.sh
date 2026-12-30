# Gets upstream's code at the commit that everything here is compared to. For the other scripts.

commit=29d28b2690d4b7638166dc2510109e07f60ae481
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

get_upstream() {
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT

    if [ -n "${UPSTREAM:-}" ]; then
        git clone --quiet "file://$(cd "$UPSTREAM" && pwd)" "$work/upstream"
    else
        git init --quiet "$work/upstream"
        git -C "$work/upstream" fetch --quiet --depth 1 https://github.com/nimiq/core-rs-albatross "$commit"
    fi
    git -C "$work/upstream" checkout --quiet "$commit"

    # The oracle has to be a member of the workspace, to share its lock file and profiles.
    mkdir "$work/upstream/oracle"
    cp -r "$here/Cargo.toml" "$here/src" "$here/tests" "$work/upstream/oracle"
    perl -pi -e 's/^members = \[/members = [\n  "oracle",/' "$work/upstream/Cargo.toml"
}

# Runs a cargo command on the oracle, in the current folder. Cargo has to find the programs that it
# builds, because its configuration can put them anywhere.
oracle() {
    local command=$1
    shift
    cargo "$command" --manifest-path "$work/upstream/Cargo.toml" --package albatross-light-oracle "$@"
}
