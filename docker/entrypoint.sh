#!/bin/sh
# Starts the command as a user that is not root.
#
# Started as root (the default): moss runs as PUID:PGID (default 1000:1000),
# and /config is given to that user when it belongs to another one. The groups
# that own the GPU render nodes in /dev/dri are added, so hardware transcoding
# works when the device is passed in.
# Started with --user: the command runs as that user, and /config must already
# be writable by it.
set -eu

if [ "$(id -u)" != 0 ]; then
	exec "$@"
fi

PUID=${PUID:-1000}
PGID=${PGID:-1000}
case "$PUID:$PGID" in
*[!0-9:]* | :* | *:)
	echo "kownip: PUID and PGID must be numbers (got PUID=$PUID PGID=$PGID)" >&2
	exit 1
	;;
esac
if [ "$PUID" = 0 ] || [ "$PGID" = 0 ]; then
	echo "kownip: PUID and PGID must not be 0; kownip does not run as root" >&2
	exit 1
fi

mkdir -p /config
if [ "$(stat -c %u:%g /config)" != "$PUID:$PGID" ]; then
	chown -R "$PUID:$PGID" /config
fi

groups=$PGID
for node in /dev/dri/renderD* /dev/dri/card*; do
	[ -e "$node" ] || continue
	gid=$(stat -c %g "$node")
	[ "$gid" = 0 ] && continue
	case ",$groups," in
	*",$gid,"*) ;;
	*) groups="$groups,$gid" ;;
	esac
done

exec setpriv --reuid="$PUID" --regid="$PGID" --groups="$groups" --inh-caps=-all -- "$@"
