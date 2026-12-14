%global debug_package %{nil}
Name:           labwc-panel-gtk4
Version:        %{panel_version}
Release:        1%{?dist}
Summary:        A Wayland desktop panel for labwc
License:        MIT
URL:            https://github.com/wintergreen-dream/labwc-panel-gtk4
Source0:        payload.tar
Requires:       gtk4 >= 4.10
Recommends:     gtklock

%description
A Wayland desktop panel for labwc, written in Rust and GTK 4.

%prep
%setup -q -c -T
tar -xf %{SOURCE0}

%install
mkdir -p %{buildroot}
cp -a usr %{buildroot}/

%files
%{_bindir}/labwc-panel-gtk4
%license %{_licensedir}/labwc-panel-gtk4/LICENSE
%doc %{_docdir}/labwc-panel-gtk4/panel.ini
