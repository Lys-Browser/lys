#!/bin/bash
# Makes the packages for Debian and Ubuntu, for Fedora and for Arch: package/build.sh [folder for the packages]
# Needs dpkg-dev, rpm, libarchive-tools and zstd, on Debian or Ubuntu. The oldest system that can install them is
# given by the libraries of the one that builds them.
set -euo pipefail
umask 022
here=$(cd "$(dirname "$0")" && pwd)
out=$(realpath "${1:-.}")
cd "$here/.."
target=${CARGO_TARGET_DIR:-$PWD/target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

cargo build --release --locked
engine=$(find "$target/release/build" -name libcef.so -printf '%T@ %h\n' | sort -n | tail -1 | cut -d' ' -f2-)

work=$target/package
root=$work/lys
deb=$work/deb
about="Web browser with tabs sorted into spaces"
more="A fast, lightweight browser with a native interface and a built-in ad blocker."
site=https://lysbrowser.com
lib=$root/usr/lib/lys
doc=$root/usr/share/doc/lys
rm -rf "$work"
mkdir -p "$lib" "$doc" "$root/usr/bin" "$root/usr/share/applications"

# What the engine reads is beside it, under the names it has there.
cp "$engine"/{*.pak,*.bin,*.so,*.so.1,icudtl.dat,vk_swiftshader_icd.json} "$lib"
cp -r "$engine/locales" "$lib"
cp "$target/release/lys-linux" "$lib/lys"
strip "$lib"/{lys,*.so,*.so.1}
find "$lib" -type f -exec chmod 644 {} +
chmod 755 "$lib/lys"
# Isolates the pages where the system does not let programs do it alone, like Ubuntu since 24.04.
install -m 4755 -s "$engine/chrome-sandbox" "$lib/chrome-sandbox"
ln -s ../lib/lys/lys "$root/usr/bin/lys"

install -m 644 "$here/lys.desktop" "$root/usr/share/applications/lys.desktop"
# What the desktop says when an update needs the password.
install -Dm 644 "$here/com.lysbrowser.lys.policy" "$root/usr/share/polkit-1/actions/com.lysbrowser.lys.policy"
install -Dm 644 ../assets/lys.png "$root/usr/share/icons/hicolor/512x512/apps/lys.png"
install -Dm 644 ../assets/lys.svg "$root/usr/share/icons/hicolor/scalable/apps/lys.svg"
install -m 644 "$here/copyright" "$doc/copyright"
gzip -9nc "$engine/CREDITS.html" > "$doc/CREDITS.html.gz"

# --- Debian and Ubuntu ---
cp -al "$root" "$deb"
mkdir "$deb/DEBIAN"
# Ubuntu 24.04 and Debian 13 added `t64` to the names of some libraries. The older names work as well.
mkdir "$work/debian"
echo "Source: lys" > "$work/debian/control"
needs=$(cd "$work" && dpkg-shlibdeps -O --ignore-missing-info -xlys -l"$lib" "$lib/lys" "$lib/libcef.so" 2> "$work/shlibdeps.log" |
    sed -n 's/^shlibs:Depends=//p' | sed -E 's/([a-z0-9.+-]+)t64( \([^)]*\))?/\1t64\2 | \1\2/g')
test -n "$needs"

cat > "$deb/DEBIAN/control" <<END
Package: lys
Version: $version
Architecture: amd64
Maintainer: Lys Browser <Lys-Browser@users.noreply.github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $needs, xdg-utils
Recommends: xdg-desktop-portal, pkexec
Suggests: speech-dispatcher
Provides: www-browser
Section: web
Priority: optional
Homepage: $site
Description: $about
 $more
END
(cd "$deb" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$deb/DEBIAN/md5sums"
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/Lys_${version}_amd64.deb"

# --- Fedora ---
# Debian already has the text of the license. The others get it with Lys.
install -Dm 644 ../LICENSE "$root/usr/share/licenses/lys/LICENSE"
# rpm finds the libraries that Lys needs by itself. Those that come with Lys are nobody else's business.
cat > "$work/lys.spec" <<END
%global __requires_exclude ^lib(cef|EGL|GLESv2|vk_swiftshader|vulkan)\\.so
%global __provides_exclude_from ^/usr/lib/lys/
%global __os_install_post %{nil}
%global debug_package %{nil}
%global _build_id_links none
%global _binary_payload w19T0.zstdio
%global _buildhost localhost
Name: lys
Version: $version
Release: 1
Summary: $about
License: GPL-3.0-or-later AND BSD-3-Clause
URL: $site
Requires: xdg-utils
Recommends: xdg-desktop-portal
Recommends: polkit
Suggests: speech-dispatcher

%description
$more

%install
cp -a "$root/usr" "%{buildroot}/"

%files
%defattr(-,root,root,-)
/usr/bin/lys
/usr/lib/lys
%attr(4755,root,root) /usr/lib/lys/chrome-sandbox
/usr/share/applications/lys.desktop
/usr/share/polkit-1/actions/com.lysbrowser.lys.policy
/usr/share/icons/hicolor/*/apps/lys.*
%doc /usr/share/doc/lys
%license /usr/share/licenses/lys
END
rpmbuild -bb --quiet --target x86_64 --define "_topdir $work/rpm" --define "_rpmdir $out" \
    --define "_rpmfilename Lys-$version.x86_64.rpm" "$work/lys.spec"

# --- Arch ---
cat > "$root/.PKGINFO" <<END
pkgname = lys
pkgbase = lys
pkgver = $version-1
pkgdesc = $about
url = $site
builddate = $(date +%s)
packager = Lys Browser <Lys-Browser@users.noreply.github.com>
size = $(du -sb "$root/usr" | cut -f1)
arch = x86_64
license = GPL-3.0-or-later
license = BSD-3-Clause
optdepend = xdg-desktop-portal: file and screen pickers of the desktop
optdepend = polkit: updates from Lys itself
optdepend = speech-dispatcher: voices of the system
optdepend = xorg-xwayland: needed on Wayland
END
for name in alsa-lib at-spi2-core cairo dbus expat gcc-libs glib2 'glibc>=2.39' libcups libudev.so libx11 libxcb \
    libxcomposite libxdamage libxext libxfixes libxkbcommon libxkbcommon-x11 libxrandr mesa nspr nss pango xdg-utils; do
    echo "depend = $name"
done >> "$root/.PKGINFO"
(
    cd "$root"
    owner=(--uid 0 --gid 0 --uname root --gname root)
    bsdtar -czf .MTREE --format=mtree "${owner[@]}" \
        --options='!all,use-set,type,uid,gid,mode,time,size,sha256,link' .PKGINFO usr
    bsdtar -cf - "${owner[@]}" .PKGINFO .MTREE usr | zstd -q -19 -T0 -f -o "$out/lys-$version-1-x86_64.pkg.tar.zst"
)
