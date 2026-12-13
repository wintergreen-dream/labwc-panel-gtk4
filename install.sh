#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: bash install.sh [--autostart | --disable-autostart]
                              [--config-dir DIRECTORY | --merge-config]

Without flags, install the panel in ~/.local/bin and disable startup entries for its legacy applets.
--autostart          Install the panel and start it at labwc login.
--disable-autostart  Remove the installer-managed autostart block.
--config-dir        Use the directory passed to labwc -C.
--merge-config      Indicate that labwc runs with --merge-config.
EOF
}

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

config_root=${XDG_CONFIG_HOME:-"$HOME/.config"}
case "$config_root" in
    /*) ;;
    *) config_root="$HOME/.config" ;;
esac
labwc_config="$config_root/labwc"
custom_config=false
merge_config=false
autostart_action=
while (($#)); do
    case "$1" in
        --autostart|--disable-autostart)
            [[ -z "$autostart_action" ]] || fail 'Choose only one autostart mode.'
            autostart_action=$1
            ;;
        --config-dir)
            [[ ${2:-} = /* ]] || fail 'Pass an absolute path to --config-dir.'
            labwc_config=$2
            custom_config=true
            shift
            ;;
        --merge-config) merge_config=true ;;
        -h|--help) usage; exit 0 ;;
        *) fail "Unknown argument: $1" ;;
    esac
    shift
done
if "$custom_config" && "$merge_config"; then
    fail 'Use either --config-dir or --merge-config.'
fi

source_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
work_dir=$(mktemp -d)
bin_stage=
config_stage=
autostart_stage=
cleanup() {
    [[ -z "$autostart_stage" ]] || rm -f -- "$autostart_stage"
    [[ -z "$config_stage" ]] || rm -f -- "$config_stage"
    [[ -z "$bin_stage" ]] || rm -rf -- "$bin_stage"
    rm -rf -- "$work_dir"
}
trap cleanup EXIT

state_root=${XDG_STATE_HOME:-"$HOME/.local/state"}
case "$state_root" in
    /*) ;;
    *) state_root="$HOME/.local/state" ;;
esac
mkdir -p -- "$state_root/labwc-panel"
exec 9>"$state_root/labwc-panel/install.lock"
flock -x 9

autostart_file="$labwc_config/autostart"
prepare_autostart() {
    local original=/dev/null directory status
    if [[ -L "$autostart_file" ]]; then
        autostart_file=$(realpath -e -- "$autostart_file") ||
            fail 'The autostart symlink points to a missing file.'
    fi
    if [[ -e "$autostart_file" ]]; then
        [[ -f "$autostart_file" && -r "$autostart_file" ]] ||
            fail "Could not read $autostart_file"
        original=$autostart_file
    elif [[ "$autostart_action" != --autostart ]]; then
        return
    elif ! "$custom_config" && ! "$merge_config"; then
        local -a config_dirs
        IFS=: read -r -a config_dirs <<< "${XDG_CONFIG_DIRS:-/etc/xdg}"
        for directory in "${config_dirs[@]}"; do
            [[ "$directory" = /* && -f "$directory/labwc/autostart" ]] || continue
            original="$directory/labwc/autostart"
            break
        done
    fi

    if [[ "$autostart_action" = --disable-autostart ]] && ! awk '
        /^# BEGIN labwc-panel-suite$/ { inside = 1 }
        /^# END labwc-panel-suite$/ { inside = 0 }
        inside && /labwc-panel-gtk4/ { found = 1 }
        END { exit !found }
    ' "$original"; then
        return
    fi

    cat > "$work_dir/autostart-block" <<'EOF'
# BEGIN labwc-panel-suite
"$HOME/.local/bin/labwc-panel-gtk4" &
# END labwc-panel-suite
EOF
    LABWC_SUITE_BLOCK="$work_dir/autostart-block" awk -v enable="$autostart_action" '
        BEGIN { block = ENVIRON["LABWC_SUITE_BLOCK"] }
        function add_block( line) {
            if (enable != "--autostart" || written) return
            while ((getline line < block) > 0) print line
            close(block)
            written = 1
        }
        /^# BEGIN labwc-panel-suite$/ {
            if (inside) exit 1
            inside = 1
            add_block()
            if (enable == "") print
            next
        }
        /^# END labwc-panel-suite$/ {
            if (!inside) { malformed = 1; exit 1 }
            inside = 0
            if (enable == "") print
            next
        }
        function suite_command(line,    prefix) {
            sub(/^[[:blank:]]*/, "", line)
            sub(/[[:blank:]]+#.*$/, "", line)
            sub(/[[:blank:]]*&?[[:blank:]]*$/, "", line)
            prefix = ENVIRON["HOME"] "/.local/bin/"
            if (index(line, "\"" prefix) == 1) {
                line = substr(line, length(prefix) + 2)
                sub(/"/, "", line)
            } else if (index(line, prefix) == 1) {
                line = substr(line, length(prefix) + 1)
            } else if (line ~ /^"[$]HOME\/\.local\/bin\//) {
                sub(/^"[$]HOME\/\.local\/bin\//, "", line)
                sub(/"/, "", line)
            } else {
                sub(/^(~|[$]HOME)\/\.local\/bin\//, "", line)
            }
            if (line ~ /^labwc-(brightness|volume|battery)(-gtk4)?([[:blank:]]+--(low|device)[[:blank:]]+[a-zA-Z0-9_.-]+)?$/)
                return "applet"
            if (line ~ /^labwc-panel(-rust|-gtk4)?$/)
                return "panel"
            return ""
        }
        !inside || enable == "" {
            command = suite_command($0)
            if (enable != "--disable-autostart" && command == "applet") {
                print "# Applet replaced by a built-in module: " $0
                migrated = 1
            } else if (enable == "--autostart" && command == "panel")
                print "# Replaced by GTK 4 panel autostart: " $0
            else print
        }
        END {
            if (inside || malformed) exit 1
            if (enable == "" && !migrated) exit 3
            add_block()
        }
    ' "$original" > "$work_dir/autostart" || {
        status=$?
        if [[ "$status" = 3 && -z "$autostart_action" ]]; then
            return 0
        fi
        fail "Check the boundaries of the labwc-panel-suite block in $original"
    }

    if [[ -e "$autostart_file" ]] && cmp -s -- "$autostart_file" "$work_dir/autostart"; then
        return
    fi
    mkdir -p -- "$(dirname -- "$autostart_file")"
    autostart_stage=$(mktemp -- "$(dirname -- "$autostart_file")/.autostart.XXXXXX")
    cat "$work_dir/autostart" > "$autostart_stage"
    if [[ "$original" = /dev/null ]]; then
        chmod 0755 "$autostart_stage"
    else
        chmod --reference="$original" "$autostart_stage"
    fi
}

if [[ "$autostart_action" = --disable-autostart ]]; then
    prepare_autostart
    if [[ -n "$autostart_stage" ]]; then
        mv -fT -- "$autostart_stage" "$autostart_file"
        printf 'GTK 4 panel autostart disabled.\n'
    else
        printf 'No GTK 4 panel autostart block found.\n'
    fi
    exit 0
fi

command -v cargo >/dev/null || fail 'Install Rust and GCC to build the panel.'
jobs=${CARGO_BUILD_JOBS:-1}
[[ "$jobs" =~ ^[1-9][0-9]*$ ]] || fail 'CARGO_BUILD_JOBS must be a positive integer.'
build_dir=${CARGO_TARGET_DIR:-"$source_dir/target"}
[[ "$build_dir" = /* ]] || build_dir="$PWD/$build_dir"
cargo build --manifest-path "$source_dir/Cargo.toml" --target-dir "$build_dir" --release --locked -j "$jobs"
prepare_autostart

bin_dir="$HOME/.local/bin"
mkdir -p -- "$bin_dir"
bin_stage=$(mktemp -d -- "$bin_dir/.labwc-panel.XXXXXX")
binary=labwc-panel-gtk4
[[ ! -d "$bin_dir/$binary" ]] || fail "A directory already exists at the executable path: $bin_dir/$binary"
install -m 0755 -- "$build_dir/release/$binary" "$bin_stage/$binary"

data_root=${XDG_DATA_HOME:-"$HOME/.local/share"}
case "$data_root" in
    /*) ;;
    *) data_root="$HOME/.local/share" ;;
esac
locale_dir="$data_root/labwc-panel/locales"
mkdir -p -- "$locale_dir"
for catalog in "$source_dir"/locales/*.ftl; do
    # User overrides live separately under XDG_CONFIG_HOME.
    install -m 0644 -- "$catalog" "$locale_dir/"
done

panel_config="$config_root/labwc-panel/panel.ini"
if [[ ! -e "$panel_config" && ! -L "$panel_config" ]]; then
    mkdir -p -- "$(dirname -- "$panel_config")"
    config_stage=$(mktemp -- "$(dirname -- "$panel_config")/.panel.ini.XXXXXX")
    install -m 0644 -- "$source_dir/panel.ini" "$config_stage"
    if ! ln -T -- "$config_stage" "$panel_config"; then
        [[ -e "$panel_config" || -L "$panel_config" ]] || fail "Could not create $panel_config"
    fi
fi

mv -fT -- "$bin_stage/$binary" "$bin_dir/$binary"
if [[ -n "$autostart_stage" ]]; then
    if [[ -f "$autostart_file" ]]; then
        backup=$(mktemp -- "$autostart_file.before-gtk4.XXXXXX")
        cp -p -- "$autostart_file" "$backup"
        printf 'Previous autostart backup: %s\n' "$backup"
    fi
    mv -fT -- "$autostart_stage" "$autostart_file"
fi
"$bin_dir/labwc-panel-gtk4" --version
printf 'Installed in %s\n' "$bin_dir"
if [[ "$autostart_action" = --autostart ]]; then
    printf 'The panel will start the next time you log in to labwc.\n'
fi
