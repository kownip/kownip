#!/usr/bin/env bash
# M-L2 step 15c: each error code is declared in the crate that owns it: the
# lowest crate that every user of the code depends on (generic words whose
# users share no feature stay in moss-platform).
#
#   [<path>::]api::codes::EMPTY_PATCH -> crate::codes::EMPTY_PATCH (moss-catalog)
#                                     -> moss_catalog::codes::EMPTY_PATCH (others)
#
# Run it after step-15b-codes.sh. The owner table is below; a code that is
# not in it fails. Hand edits of the step: the error_codes! blocks in
# crates/<x>/src/codes.rs and src/codes.rs, `pub mod codes;` in each lib.rs,
# the tests, and the regenerated api/openapi.yaml.
#
# Idempotent: a rerun finds nothing to rewrite. A branch that rebases over
# the step runs it to rewrite its own changes; a code the branch adds goes
# into its owner's codes.rs (and this table) by hand.
#
# Usage: scripts/crate-split/step-15c-codes.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

OWNERS=$(cat <<'EOF'
moss_platform INVALID_KIND INVALID_LIMIT INVALID_NAME INVALID_QUERY NOT_IMPLEMENTED INVALID_USER EXPORT_OFF
moss_platform INVALID_CURSOR INVALID_JSON INVALID_QUERY_STRING UNAUTHENTICATED FORBIDDEN
moss_platform RECENT_SIGN_IN_REQUIRED NOT_FOUND BODY_TIMEOUT BODY_TOO_LARGE UNSUPPORTED_MEDIA_TYPE INTERNAL
moss_platform RATE_LIMITED
moss_accounts INVALID_PREFERENCE NO_PREFERENCE UNKNOWN_PREFERENCE TOO_MANY_ATTEMPTS
moss_catalog EMPTY_PATCH INVALID_COLLECTION_ID INVALID_GENRE INVALID_ID INVALID_ITEMS INVALID_LIBRARY_ID
moss_catalog INVALID_MIN_ITEMS INVALID_PATH INVALID_POSITION INVALID_ROOT_PATH INVALID_SCAN_INTERVAL
moss_catalog INVALID_SCAN_SCHEDULE INVALID_SEASON INVALID_SORT INVALID_TAG INVALID_WIDTH INVALID_YEAR
moss_catalog NOT_A_DIRECTORY TOO_MANY_SHORTCUTS UNSAFE_ROOT FILES_NOT_WRITABLE PERMISSION_DENIED
moss_catalog PATH_NOT_FOUND LIBRARY_BUSY LIBRARY_EXISTS FILES_NOT_DELETED
moss_metadata INVALID_SEGMENTS DETECTION_OFF NOT_PROBED
moss_playback INVALID_CLIENT_NAME INVALID_PREFERENCES INVALID_PROFILE INVALID_QUALITY INVALID_SUBTITLE
moss_playback FORBIDDEN_ORIGIN FILE_NOT_FOUND NO_PROGRESS NO_PLAYABLE_FILE USER_IN_ROOM BAD_NAME CANNOT_PLAY
moss_playback NO_FILE PROBE_FAILED PREPARING SOURCE_UNAVAILABLE TRANSCODE_BUSY
moss_acquisition INVALID_DOWNLOAD_CLIENT INVALID_INDEXER INVALID_PATH_MAPPING INVALID_REASON INVALID_REQUEST
moss_acquisition INVALID_STATE MISSING_PERMISSION FOLDER_TAKEN REQUEST_EXISTS REQUEST_STATE
moss_search ONLINE_SEARCH_DISABLED PROVIDER_ERROR NO_PROVIDERS
moss_admin INVALID_ACCESS INVALID_AFTER INVALID_CLIENT INVALID_DEPENDENTS INVALID_EMAIL INVALID_FORMAT
moss_admin INVALID_GRAB INVALID_LAST_EVENT_ID INVALID_LEVEL INVALID_NAMING INVALID_NOTE INVALID_PRIORITY
moss_admin INVALID_RELEASE_NAME INVALID_REPORT INVALID_ROLE INVALID_SCHEDULE INVALID_SETTING
moss_admin DOTTED_SETTING_NAME INVALID_SIZE_LIMITS INVALID_STEP INVALID_TIME INVALID_TITLE INVALID_VALUE
moss_admin INVALID_WINDOW UNKNOWN_FORMAT ALREADY_RUNNING CLIENT_HAS_DEPENDENTS DOWNLOAD_CLIENT_NAME_TAKEN
moss_admin EMAIL_TAKEN FORMAT_NAME_TAKEN GRAB_CLOSED GRAB_EXISTS HISTORY_NOT_FAILABLE
moss_admin INDEXER_LIMIT_REACHED INDEXER_NAME_TAKEN JOB_INACTIVE LAST_ADMIN NO_DOWNLOAD_CLIENT NO_PROFILE
moss_admin NOT_FAILED NOT_IN_LIBRARY NOT_PAUSED NOT_RUNNABLE NOT_RUNNING NOT_USENET_CLIENT
moss_admin PAUSE_UNSUPPORTED PATH_MAPPING_TAKEN PROFILE_NAME_TAKEN ROLE_NAME_TAKEN ROLE_RESTRICTS_CLIENT
moss_admin USERNAME_TAKEN ISSUES_FULL DOWNLOAD_CLIENT_ERROR INDEXER_ERROR
moss INVALID_CLIENT_FIELD INVALID_PASSKEY_NAME INVALID_PASSWORD INVALID_PROVIDER_FIELD INVALID_TTL
moss INVALID_USERNAME PASSKEY_REJECTED INVALID_CREDENTIALS INVALID_LOGIN_CODE DAV_NEEDS_HTTPS
moss PASSWORD_SIGNIN_OFF PUBLIC_URL_MISMATCH ALREADY_SET_UP CLIENT_IS_PUBLIC ISSUER_HAS_LINKS
moss ISSUER_TAKEN LAST_SIGN_IN_METHOD OIDC_UNAVAILABLE PASSKEY_EXISTS PASSKEYS_UNAVAILABLE
moss PROVIDER_HAS_DEPENDENTS PROVIDER_LABEL_TAKEN PUBLIC_URL_REQUIRED REAUTHENTICATION_REQUIRED
moss SIGNIN_PROVIDER_OFF TOO_MANY_SECRETS SIGNIN_PROVIDER_UNREACHABLE SIGNIN_BUSY UNHEALTHY
EOF
)
export OWNERS

for c in accounts catalog metadata playback acquisition search admin; do
    if [[ ! -f crates/$c/src/codes.rs ]]; then
        echo "step-15c-codes: crates/$c/src/codes.rs is missing (it comes with the step-15c commit)" >&2
        exit 1
    fi
done

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

status=0
rs_files src tests benches examples crates ':!crates/platform/src/api/codes.rs' | xargs -0 -r perl -0777 -pi -e '
    BEGIN {
        for (split /\n/, $ENV{OWNERS}) {
            my ($crate, @codes) = split;
            $owner{$_} = $crate for @codes;
        }
    }
    my $here = $ARGV =~ m{^crates/(\w+)/src/} ? "moss_$1" : $ARGV =~ m{^src/} ? "moss" : "";
    my $api = $ARGV =~ m{^crates/platform/src/api/};
    s{(?<![\$\w:])((?:\w+::)*)codes::([A-Z][A-Z_]*)\b}{
        my ($all, $path, $name) = ($&, $1, $2);
        if ($name eq "ALL" || !($path =~ /\bapi::$/ || ($api && $path =~ /^(?:super::)?$/))) {
            $all
        } elsif (!defined $owner{$name}) {
            print STDERR "step-15c-codes: $ARGV: $name is not in the owner table\n";
            $failed = 1;
            $all
        } elsif ($owner{$name} eq "moss_platform") {
            $all
        } else {
            ($owner{$name} eq $here ? "crate" : $owner{$name}) . "::codes::$name"
        }
    }ge;
    END { exit 1 if $failed }
' || status=1

cargo fmt --all
exit $status
