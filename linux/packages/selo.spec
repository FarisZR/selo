Name: selo
Version: %{version_number}
Release: 1
Summary: Send files between your paired devices
License: MIT
URL: https://getselo.app
Requires: systemd, dbus, ca-certificates

# The Rust build already strips the binary. Ship the same bytes in both formats.
%global __os_install_post %{nil}
%global _build_id_links none

%description
Selo command line and per-user background service. The optional desktop
app is distributed separately through Flatpak.

%install
cp -a %{stage}/. %{buildroot}

%files
/usr/bin/selo
/usr/lib/systemd/user/selo.service
/usr/share/dbus-1/services/io.github.fariszr.Selo*.service
%license /usr/share/doc/selo/copyright
