// Palettes and theme names from labwc-theme-studio v0.1.0.
use super::{Palette, Theme, Variant};

pub(super) const ADWAITA_ID: &str = "adwaita-default";

pub(super) static THEMES: &[Theme] = &[
    Theme {
        id: ADWAITA_ID,
        name: "default",
        dark: default_variant("#242424", "#ffffff", "#3584e4"),
        light: default_variant("#fafafa", "#000000", "#3584e4"),
    },
    Theme {
        id: "norton",
        name: "Norton Commander",
        dark: Variant {
            colors: Palette {
                background: "#000080",
                foreground: "#ffffff",
                accent: "#00aaaa",
            },
            qt5: include_str!("assets/norton/dark/qt5.conf"),
            qt6: include_str!("assets/norton/dark/qt6.conf"),
            labwc: include_str!("assets/norton/dark/themerc-override"),
        },
        light: Variant {
            colors: Palette {
                background: "#eef2fa",
                foreground: "#252d40",
                accent: "#4e6096",
            },
            qt5: include_str!("assets/norton/light/qt5.conf"),
            qt6: include_str!("assets/norton/light/qt6.conf"),
            labwc: include_str!("assets/norton/light/themerc-override"),
        },
    },
    Theme {
        id: "norton-midnight",
        name: "Norton Midnight",
        dark: Variant {
            colors: Palette {
                background: "#012b5e",
                foreground: "#ffffff",
                accent: "#3f6ecc",
            },
            qt5: include_str!("assets/norton-midnight/dark/qt5.conf"),
            qt6: include_str!("assets/norton-midnight/dark/qt6.conf"),
            labwc: include_str!("assets/norton-midnight/dark/themerc-override"),
        },
        light: Variant {
            colors: Palette {
                background: "#edf2f6",
                foreground: "#24313c",
                accent: "#3e697f",
            },
            qt5: include_str!("assets/norton-midnight/light/qt5.conf"),
            qt6: include_str!("assets/norton-midnight/light/qt6.conf"),
            labwc: include_str!("assets/norton-midnight/light/themerc-override"),
        },
    },
    Theme {
        id: "amber",
        name: "Amber Commander",
        dark: Variant {
            colors: Palette {
                background: "#241a0e",
                foreground: "#fff4d6",
                accent: "#f0a202",
            },
            qt5: include_str!("assets/amber/dark/qt5.conf"),
            qt6: include_str!("assets/amber/dark/qt6.conf"),
            labwc: include_str!("assets/amber/dark/themerc-override"),
        },
        light: Variant {
            colors: Palette {
                background: "#f8f1e5",
                foreground: "#382f23",
                accent: "#946020",
            },
            qt5: include_str!("assets/amber/light/qt5.conf"),
            qt6: include_str!("assets/amber/light/qt6.conf"),
            labwc: include_str!("assets/amber/light/themerc-override"),
        },
    },
    Theme {
        id: "windows-95-dark-gray",
        name: "Windows 95 Dark Gray",
        dark: Variant {
            colors: Palette {
                background: "#3c3c3c",
                foreground: "#ededed",
                accent: "#2d2d2d",
            },
            qt5: include_str!("assets/windows-95-dark-gray/dark/qt5.conf"),
            qt6: include_str!("assets/windows-95-dark-gray/dark/qt6.conf"),
            labwc: include_str!("assets/windows-95-dark-gray/dark/themerc-override"),
        },
        light: Variant {
            colors: Palette {
                background: "#f1f2f3",
                foreground: "#2e3238",
                accent: "#616e7e",
            },
            qt5: include_str!("assets/windows-95-dark-gray/light/qt5.conf"),
            qt6: include_str!("assets/windows-95-dark-gray/light/qt6.conf"),
            labwc: include_str!("assets/windows-95-dark-gray/light/themerc-override"),
        },
    },
    Theme {
        id: "windows-95-chocolate",
        name: "Windows 95 Chocolate",
        dark: Variant {
            colors: Palette {
                background: "#24180f",
                foreground: "#d8cfc2",
                accent: "#a29b92",
            },
            qt5: include_str!("assets/windows-95-chocolate/dark/qt5.conf"),
            qt6: include_str!("assets/windows-95-chocolate/dark/qt6.conf"),
            labwc: include_str!("assets/windows-95-chocolate/dark/themerc-override"),
        },
        light: Variant {
            colors: Palette {
                background: "#f6eee8",
                foreground: "#3b2e28",
                accent: "#8b5c52",
            },
            qt5: include_str!("assets/windows-95-chocolate/light/qt5.conf"),
            qt6: include_str!("assets/windows-95-chocolate/light/qt6.conf"),
            labwc: include_str!("assets/windows-95-chocolate/light/themerc-override"),
        },
    },
    Theme {
        id: "kombu-green",
        name: "Kombu Green",
        dark: Variant {
            colors: Palette {
                background: "#383d33",
                foreground: "#e7e8e6",
                accent: "#50564a",
            },
            qt5: include_str!("assets/kombu-green/dark/qt5.conf"),
            qt6: include_str!("assets/kombu-green/dark/qt6.conf"),
            labwc: include_str!("assets/kombu-green/dark/themerc-override"),
        },
        light: Variant {
            colors: Palette {
                background: "#edf2e9",
                foreground: "#2d372d",
                accent: "#526e54",
            },
            qt5: include_str!("assets/kombu-green/light/qt5.conf"),
            qt6: include_str!("assets/kombu-green/light/qt6.conf"),
            labwc: include_str!("assets/kombu-green/light/themerc-override"),
        },
    },
];

const fn default_variant(
    background: &'static str,
    foreground: &'static str,
    accent: &'static str,
) -> Variant {
    Variant {
        colors: Palette {
            background,
            foreground,
            accent,
        },
        qt5: "",
        qt6: "",
        labwc: "",
    }
}
