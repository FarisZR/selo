#!/bin/bash
# Test through the real package managers. No systemd session is needed to install.
set -euo pipefail
version=$1
for image in debian:12 ubuntu:22.04; do
    docker run --rm -v "$PWD/site:/repo:ro" "$image" sh -ec '
        echo "deb [signed-by=/repo/selo.asc] file:/repo/apt ./" > /etc/apt/sources.list.d/selo.list
        apt-get update
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends selo
        test "$(selo --version)" = "selo $1"
        test -f /usr/lib/systemd/user/selo.service
        test -f /usr/share/dbus-1/services/io.github.fariszr.Selo.Control.service
    ' sh "$version"
done
for image in almalinux:9 fedora:latest; do
    docker run --rm -v "$PWD/site:/repo:ro" "$image" sh -ec '
        printf "%s\n" "[selo]" "name=Selo" "baseurl=file:///repo/rpm" \
            "gpgkey=file:///repo/selo.asc" "gpgcheck=1" "repo_gpgcheck=1" > /etc/yum.repos.d/selo.repo
        dnf install -y selo
        test "$(selo --version)" = "selo $1"
        test -f /usr/lib/systemd/user/selo.service
        test -f /usr/share/dbus-1/services/io.github.fariszr.Selo.Control.service
    ' sh "$version"
done
