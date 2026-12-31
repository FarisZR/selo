#!/bin/bash
# Run from the project root with a fresh output directory and one signing key.
set -euo pipefail
version=$1
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
key=$(gpg --batch --with-colons --list-secret-keys | awk -F: '$1=="fpr" {print $10; exit}')
test -n "$key"
mkdir site
mkdir site/apt site/rpm
gpg --armor --export "$key" > site/selo.asc
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for arch in x86_64 aarch64; do
    case $arch in
        x86_64) deb=amd64 ;;
        aarch64) deb=arm64 ;;
    esac
    stage=$work/$arch
    install -Dm755 "bin/$arch/selo" "$stage/usr/bin/selo"
    install -Dm644 linux/data/selo.service "$stage/usr/lib/systemd/user/selo.service"
    install -Dm644 -t "$stage/usr/share/dbus-1/services" linux/data/io.github.fariszr.Selo*.service
    install -Dm644 LICENSE "$stage/usr/share/doc/selo/copyright"

    rpmbuild -bb --target "$arch" --define "_topdir $work/rpmbuild" \
        --define "stage $stage" --define "version_number $version" linux/packages/selo.spec
    mv "$work/rpmbuild/RPMS/$arch/"*.rpm site/rpm/

    mkdir "$stage/DEBIAN"
    cat > "$stage/DEBIAN/control" <<CONTROL
Package: selo
Version: $version-1
Architecture: $deb
Maintainer: FarisZR <35614734+FarisZR@users.noreply.github.com>
Section: net
Priority: optional
Depends: libc6 (>= 2.34), libgcc-s1, systemd, dbus, ca-certificates
Homepage: https://getselo.app
Description: Send files between your paired devices
 Selo command line and per-user background service.
CONTROL
    dpkg-deb --root-owner-group -Zxz --build "$stage" site/apt/
done

(
    cd site/apt
    apt-ftparchive packages . > Packages
    gzip -n -k Packages
    apt-ftparchive -o APT::FTPArchive::Release::Origin=Selo release . > "$work/Release"
    gpg --batch --clearsign -o InRelease "$work/Release"
)

rpmsign --define "__gpg /usr/bin/gpg" --define "_gpg_name $key" --addsign site/rpm/*.rpm
rpm --dbpath "$work/keys" --import site/selo.asc
rpm --dbpath "$work/keys" -K site/rpm/*.rpm
createrepo_c site/rpm
gpg --batch --armor --detach-sign site/rpm/repodata/repomd.xml

# Pages must return a real 404 for missing metadata, without its SPA fallback.
echo 'Not found' > site/404.html
printf '/*\n  Cache-Control: no-cache\n' > site/_headers
if find site -type f -size +25M | grep .; then
    echo 'Package exceeds the Cloudflare Pages file size limit.' >&2
    exit 1
fi
