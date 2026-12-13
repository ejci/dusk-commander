//! `cargo xtask readme-shots [--no-build] [name…]`: the pictures in the README and the docs.
//!
//! Plays the scenarios in `ui-snapshots/showcase/` like `ui-snapshots` does, but on a made-up
//! home folder with a believable project in it, at the display's full resolution, and writes
//! the pictures to `docs/images/`. Nothing in them comes from this Mac: the home folder, the
//! Git history (fixed dates, made-up authors), file dates (relative to a fixed "now") and the
//! machine details are all fixtures.
//!
//! The home folder is `/Users/Shared/demo`, so the path bar reads like a real Mac's. It is
//! created for the run and removed afterwards; files that look large are sparse, so they take
//! no space on disk.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::snapshots::{self, Stage, write};

const HOME: &str = "/Users/Shared/demo";
const ROOT: &str = "/tmp/duskc-showcase";
const OUT: &str = "docs/images";

pub fn run(args: &[String]) -> Result<(), String> {
    let build = !args.iter().any(|a| a == "--no-build");
    let only: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let scenarios = snapshots::scenarios_in(Path::new("ui-snapshots/showcase"), &only)?;
    if scenarios.is_empty() {
        return Err("no scenarios matched".into());
    }
    let binary = if build {
        snapshots::build_release()?
    } else {
        std::fs::canonicalize("target/release/duskc").map_err(|e| format!("target/release/duskc: {e}"))?
    };
    let home = PathBuf::from(HOME);
    let root = PathBuf::from(ROOT);
    for dir in [&home, &root] {
        let _ = std::fs::remove_dir_all(dir);
    }
    let result = (|| {
        make_home(&home)?;
        std::fs::create_dir_all(root.join("docker")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(root.join("trash")).map_err(|e| e.to_string())?;
        let stage = Stage { root: root.clone(), fx: home.clone(), home: home.clone(), showcase: true };
        let out = std::fs::canonicalize(".").map_err(|e| e.to_string())?.join(OUT);
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        for scenario in &scenarios {
            let name = scenario.file_stem().unwrap().to_string_lossy().into_owned();
            let pictures = snapshots::play(&binary, &stage, scenario, &name, &out)?;
            if name == "tour" {
                let gif = out.join("tour.gif");
                make_gif(&out, pictures, &gif)?;
                println!("{OUT}/tour.gif");
                continue;
            }
            for p in pictures {
                println!("{OUT}/{p}");
            }
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&root);
    result
}

/// A file whose size is `bytes` without taking space (sparse).
fn sized(root: &Path, rel: &str, bytes: u64) -> Result<(), String> {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::File::create(&path).and_then(|f| f.set_len(bytes)).map_err(|e| e.to_string())
}

/// A file of `bytes` real bytes, for folders whose size is measured on disk (Cleanup).
fn filled(root: &Path, rel: &str, bytes: usize) -> Result<(), String> {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&path, vec![b'x'; bytes]).map_err(|e| e.to_string())
}

/// Sets the modification time of `rel` (and, for a folder, everything in it) to `when`
/// (`YYYYMMDDhhmm`, UTC).
fn dated(root: &Path, rel: &str, when: &str) -> Result<(), String> {
    let status = Command::new("find")
        .env("TZ", "UTC")
        .arg(root.join(rel))
        .args(["-not", "-path", "*/.git/*", "-exec", "touch", "-h", "-t", when, "{}", "+"])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("touch {rel} failed")) }
}

fn commit(repo: &Path, author: (&str, &str), date: &str, message: &str) -> Result<(), String> {
    git(repo, &["add", "-A"])?;
    let out = Command::new("git")
        .args(["-c", "commit.gpgsign=false", "commit", "-qm", message])
        .env("GIT_AUTHOR_NAME", author.0)
        .env("GIT_AUTHOR_EMAIL", author.1)
        .env("GIT_COMMITTER_NAME", author.0)
        .env("GIT_COMMITTER_EMAIL", author.1)
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .current_dir(repo)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("commit: {}", String::from_utf8_lossy(&out.stderr))) }
}

fn git(repo: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new("git")
        .args(["-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr))) }
}

const MAYA: (&str, &str) = ("Maya Lind", "maya@example.com");
const TOMAS: (&str, &str) = ("Tomás Ruiz", "tomas@example.com");
const IKE: (&str, &str) = ("Ike Osei", "ike@example.com");

fn make_home(home: &Path) -> Result<(), String> {
    let lumen = home.join("Projects/lumen");
    lumen_v1(&lumen)?;
    git(&lumen, &["init", "-q"])?;
    commit(&lumen, MAYA, "2026-04-02T09:12:00+0000", "Start Lumen: Vite, React and a photo grid")?;
    write(&lumen, "src/lib/exif.ts", EXIF_TS)?;
    commit(&lumen, TOMAS, "2026-04-19T16:40:00+0000", "Read EXIF data for the info panel")?;
    write(&lumen, "compose.yaml", COMPOSE)?;
    write(
        &lumen,
        ".env.example",
        "DATABASE_URL=postgres://lumen:lumen@localhost:5432/lumen\nS3_ENDPOINT=http://localhost:9000\n",
    )?;
    commit(&lumen, IKE, "2026-05-06T11:05:00+0000", "Add Postgres and MinIO for local development")?;
    write(&lumen, "src/components/PhotoGrid.tsx", PHOTO_GRID_V2)?;
    commit(&lumen, MAYA, "2026-05-21T14:22:00+0000", "Lazy-load thumbnails outside the viewport")?;
    write(&lumen, "pnpm-lock.yaml", &lockfile("18.3.1", "3.23.8"))?;
    write(&lumen, "package.json", &package_json("^3.23.8"))?;
    commit(&lumen, TOMAS, "2026-05-28T10:03:00+0000", "Update React and zod")?;
    // Work in progress: what the Changes view shows.
    write(&lumen, "src/components/Gallery.tsx", GALLERY_V2)?;
    write(&lumen, "pnpm-lock.yaml", &lockfile("18.3.1", "3.24.1"))?;
    write(&lumen, "package.json", &package_json("^3.24.1"))?;
    git(&lumen, &["add", "package.json"])?;
    write(&lumen, "src/components/Lightbox.tsx", LIGHTBOX)?;
    // Not in Git: secrets, dependencies, build output.
    write(
        &lumen,
        ".env",
        "DATABASE_URL=postgres://lumen:lumen@localhost:5432/lumen\nS3_SECRET_KEY=demo-not-a-real-key\n",
    )?;
    for (name, version, size) in [
        ("react", "18.3.1", 316_000),
        ("react-dom", "18.3.1", 4_420_000),
        ("vite", "5.4.11", 3_100_000),
        ("zod", "3.24.1", 650_000),
        ("typescript", "5.6.3", 9_400_000),
        ("vitest", "2.1.5", 1_200_000),
    ] {
        write(
            &lumen,
            &format!("node_modules/{name}/package.json"),
            &format!("{{\"name\":\"{name}\",\"version\":\"{version}\",\"license\":\"MIT\"}}"),
        )?;
        filled(&lumen, &format!("node_modules/{name}/dist/index.js"), size)?;
    }
    write(
        &lumen,
        "node_modules/react/README.md",
        "# react\n\nReact is a JavaScript library for building user interfaces.\n",
    )?;
    filled(&lumen, "dist/assets/index-4f2a91c.js", 412_000)?;
    filled(&lumen, "dist/assets/index-9b1e3d0.css", 18_300)?;
    write(&lumen, "dist/index.html", "<!doctype html>\n<div id=\"root\"></div>\n")?;

    let api = home.join("Projects/lumen-api");
    write(&api, "Cargo.toml", CARGO_TOML)?;
    write(&api, "src/main.rs", API_MAIN)?;
    write(&api, "src/routes.rs", "use axum::Router;\n\npub fn router() -> Router {\n    Router::new()\n}\n")?;
    write(&api, "rust-toolchain.toml", "[toolchain]\nchannel = \"1.83\"\n")?;
    filled(&api, "target/debug/lumen-api", 18_200_000)?;
    filled(&api, "target/debug/deps/libtokio-3c1d.rlib", 16_000_000)?;
    filled(&api, "target/release/lumen-api", 6_800_000)?;
    git(&api, &["init", "-q"])?;
    commit(&api, IKE, "2026-05-12T08:30:00+0000", "API skeleton with axum")?;

    write(home, "Projects/notes/ideas.md", "# Ideas\n\n- Albums shared by link\n- Face grouping, on device only\n")?;
    sized(home, "Downloads/lumen-0.8.2.dmg", 48_600_000)?;
    sized(home, "Downloads/IMG_2041.jpg", 3_820_000)?;
    sized(home, "Downloads/IMG_2042.jpg", 4_105_000)?;
    sized(home, "Downloads/design-review.pdf", 2_400_000)?;
    sized(home, "Downloads/photos-export.zip", 182_000_000)?;
    write(home, "Documents/Invoices/README.txt", "Paid invoices, by year.\n")?;
    std::fs::create_dir_all(home.join("Desktop")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(home.join("Pictures")).map_err(|e| e.to_string())?;
    write(home, ".claude/CLAUDE.md", "# Global\n\nKeep answers short. Ask before running migrations.\n")?;

    // Dates relative to the fixed "now" (2026-06-01 12:00 UTC).
    dated(home, ".", "202605150900")?;
    dated(&lumen, ".", "202605281003")?;
    for (rel, when) in [
        ("src/components/Gallery.tsx", "202606011142"),
        ("src/components/Lightbox.tsx", "202606011131"),
        ("package.json", "202606011108"),
        ("pnpm-lock.yaml", "202606011108"),
        ("node_modules", "202606011108"),
        ("dist", "202605311745"),
        ("README.md", "202605210918"),
        ("AGENTS.md", "202605140930"),
        ("CLAUDE.md", "202605140930"),
        ("compose.yaml", "202605061105"),
    ] {
        dated(&lumen, rel, when)?;
    }
    dated(&api, ".", "202605300815")?;
    for (rel, when) in [
        ("Downloads/lumen-0.8.2.dmg", "202606010852"),
        ("Downloads/IMG_2041.jpg", "202605311914"),
        ("Downloads/IMG_2042.jpg", "202605311915"),
        ("Downloads/photos-export.zip", "202605292210"),
    ] {
        dated(home, rel, when)?;
    }
    Ok(())
}

fn lumen_v1(lumen: &Path) -> Result<(), String> {
    for (rel, text) in [
        ("README.md", README_MD),
        ("AGENTS.md", AGENTS_MD),
        ("CLAUDE.md", "@AGENTS.md\n\nUse pnpm, never npm.\n"),
        (
            ".claude/settings.json",
            "{\n  \"permissions\": { \"allow\": [\"Bash(pnpm test)\", \"Bash(pnpm lint)\"] }\n}\n",
        ),
        (
            ".claude/commands/release.md",
            "---\ndescription: Cut a release\n---\nBump the version, update CHANGELOG.md, tag.\n",
        ),
        (
            ".mcp.json",
            "{\n  \"mcpServers\": { \"postgres\": { \"command\": \"pg-mcp\", \"args\": [\"--read-only\"] } }\n}\n",
        ),
        (".github/workflows/ci.yml", CI_YML),
        (".gitignore", "node_modules\ndist\n.env\n"),
        (".nvmrc", "22.11.0\n"),
        ("package.json", &package_json("^3.23.0")),
        ("pnpm-lock.yaml", &lockfile("18.2.0", "3.23.0")),
        ("tsconfig.json", TSCONFIG),
        ("vite.config.ts", VITE_CONFIG),
        (
            "index.html",
            "<!doctype html>\n<html lang=\"en\">\n  <body>\n    <div id=\"root\"></div>\n    <script type=\"module\" src=\"/src/main.tsx\"></script>\n  </body>\n</html>\n",
        ),
        (
            "public/favicon.svg",
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><circle cx=\"8\" cy=\"8\" r=\"6\"/></svg>\n",
        ),
        ("src/main.tsx", MAIN_TSX),
        ("src/App.tsx", APP_TSX),
        ("src/components/Gallery.tsx", GALLERY_V1),
        ("src/components/PhotoGrid.tsx", PHOTO_GRID_V1),
        ("src/lib/api.ts", API_TS),
        ("src/styles/app.css", APP_CSS),
        ("tests/gallery.test.ts", GALLERY_TEST),
    ] {
        write(lumen, rel, text)?;
    }
    Ok(())
}

fn package_json(zod: &str) -> String {
    format!(
        r#"{{
  "name": "lumen",
  "version": "0.8.2",
  "private": true,
  "type": "module",
  "packageManager": "pnpm@9.12.0",
  "scripts": {{
    "dev": "vite",
    "build": "tsc -b && vite build",
    "preview": "vite preview",
    "test": "vitest run",
    "lint": "eslint src",
    "typecheck": "tsc --noEmit"
  }},
  "dependencies": {{
    "react": "^18.3.1",
    "react-dom": "^18.3.1",
    "zod": "{zod}"
  }},
  "devDependencies": {{
    "typescript": "^5.6.0",
    "vite": "^5.4.0",
    "vitest": "^2.1.0"
  }}
}}
"#
    )
}

fn lockfile(react: &str, zod: &str) -> String {
    format!(
        "lockfileVersion: '9.0'\n\npackages:\n\n  react@{react}:\n    resolution: {{integrity: sha512-a1}}\n\n  react-dom@{react}:\n    resolution: {{integrity: sha512-b2}}\n\n  zod@{zod}:\n    resolution: {{integrity: sha512-c3}}\n\n  vite@5.4.11:\n    resolution: {{integrity: sha512-d4}}\n\n  typescript@5.6.3:\n    resolution: {{integrity: sha512-e5}}\n\n  vitest@2.1.5:\n    resolution: {{integrity: sha512-f6}}\n"
    )
}

const README_MD: &str = r#"# Lumen

A self-hosted photo library for families and small teams. Photos stay on your own server.

## Features

- **Albums** that update themselves from folders
- **Fast browsing** of 100,000+ photos, with thumbnails loaded on demand
- **EXIF details**: camera, lens, exposure and place
- Runs on a Raspberry Pi 5 or any small server

## Develop

```sh
pnpm install
docker compose up -d
pnpm dev
```

Open http://localhost:5173. Tests run with `pnpm test`.
"#;

const AGENTS_MD: &str = r#"# Lumen

- Use pnpm. Run `pnpm typecheck` and `pnpm test` before you commit.
- Components live in `src/components`, one per file.
- Never commit `.env`. Local services come from `compose.yaml`.
"#;

const CI_YML: &str = r#"name: CI
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: pnpm/action-setup@v4
      - run: pnpm install --frozen-lockfile
      - run: pnpm typecheck && pnpm test
"#;

const COMPOSE: &str = r#"name: lumen
services:
  db:
    image: postgres:16-alpine
    environment:
      POSTGRES_USER: lumen
      POSTGRES_PASSWORD: lumen
    ports: ["5432:5432"]
    volumes: [db:/var/lib/postgresql/data]
  storage:
    image: minio/minio
    command: server /data
    ports: ["9000:9000"]
volumes:
  db:
"#;

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "jsx": "react-jsx",
    "strict": true
  },
  "include": ["src", "tests"]
}
"#;

const VITE_CONFIG: &str = r#"import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  server: { port: 5173 },
});
"#;

const MAIN_TSX: &str = r#"import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./styles/app.css";

createRoot(document.getElementById("root")!).render(<App />);
"#;

const APP_TSX: &str = r#"import { Gallery } from "./components/Gallery";

export function App() {
  return (
    <main className="app">
      <Gallery album="recent" />
    </main>
  );
}
"#;

const GALLERY_V1: &str = r#"import { useEffect, useState } from "react";
import { fetchAlbum, type Photo } from "../lib/api";
import { PhotoGrid } from "./PhotoGrid";

type Props = { album: string };

export function Gallery({ album }: Props) {
  const [photos, setPhotos] = useState<Photo[]>([]);

  useEffect(() => {
    fetchAlbum(album).then(setPhotos);
  }, [album]);

  return (
    <section className="gallery">
      <h1>{album}</h1>
      <PhotoGrid photos={photos} />
    </section>
  );
}
"#;

const GALLERY_V2: &str = r#"import { useEffect, useState } from "react";
import { fetchAlbum, type Photo } from "../lib/api";
import { Lightbox } from "./Lightbox";
import { PhotoGrid } from "./PhotoGrid";

type Props = { album: string };

export function Gallery({ album }: Props) {
  const [photos, setPhotos] = useState<Photo[]>([]);
  const [open, setOpen] = useState<Photo | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    fetchAlbum(album, controller.signal)
      .then(setPhotos)
      .catch((e) => setError(String(e)));
    return () => controller.abort();
  }, [album]);

  if (error) return <p className="error">Couldn't load {album}: {error}</p>;

  return (
    <section className="gallery">
      <h1>{album}</h1>
      <PhotoGrid photos={photos} onOpen={setOpen} />
      {open && <Lightbox photo={open} onClose={() => setOpen(null)} />}
    </section>
  );
}
"#;

const PHOTO_GRID_V1: &str = r#"import type { Photo } from "../lib/api";

export function PhotoGrid({ photos }: { photos: Photo[] }) {
  return (
    <div className="grid">
      {photos.map((p) => (
        <img key={p.id} src={p.thumb} alt={p.title} />
      ))}
    </div>
  );
}
"#;

const PHOTO_GRID_V2: &str = r#"import type { Photo } from "../lib/api";

type Props = { photos: Photo[]; onOpen?: (photo: Photo) => void };

export function PhotoGrid({ photos, onOpen }: Props) {
  return (
    <div className="grid">
      {photos.map((p) => (
        <img
          key={p.id}
          src={p.thumb}
          alt={p.title}
          loading="lazy"
          onClick={() => onOpen?.(p)}
        />
      ))}
    </div>
  );
}
"#;

const LIGHTBOX: &str = r#"import { useEffect } from "react";
import type { Photo } from "../lib/api";

export function Lightbox({ photo, onClose }: { photo: Photo; onClose: () => void }) {
  useEffect(() => {
    const close = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [onClose]);

  return (
    <div className="lightbox" onClick={onClose}>
      <img src={photo.full} alt={photo.title} />
    </div>
  );
}
"#;

const API_TS: &str = r#"import { z } from "zod";

export const Photo = z.object({
  id: z.string(),
  title: z.string(),
  thumb: z.string().url(),
  full: z.string().url(),
  takenAt: z.string().datetime().optional(),
});
export type Photo = z.infer<typeof Photo>;

export async function fetchAlbum(album: string, signal?: AbortSignal): Promise<Photo[]> {
  const res = await fetch(`/api/albums/${encodeURIComponent(album)}`, { signal });
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}`);
  return z.array(Photo).parse(await res.json());
}
"#;

const EXIF_TS: &str = r#"export type Exif = {
  camera?: string;
  lens?: string;
  exposure?: string;
  iso?: number;
};

export function describe(exif: Exif): string {
  return [exif.camera, exif.lens, exif.exposure, exif.iso && `ISO ${exif.iso}`]
    .filter(Boolean)
    .join(" · ");
}
"#;

const APP_CSS: &str = r#".grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
  gap: 6px;
}
"#;

const GALLERY_TEST: &str = r#"import { describe as exif } from "../src/lib/exif";
import { expect, test } from "vitest";

test("describes a photo", () => {
  expect(exif({ camera: "X100V", iso: 400 })).toBe("X100V · ISO 400");
});
"#;

const CARGO_TOML: &str = r#"[package]
name = "lumen-api"
version = "0.3.0"
edition = "2024"

[dependencies]
axum = "0.8"
tokio = { version = "1", features = ["full"] }
serde = { version = "1", features = ["derive"] }
"#;

const API_MAIN: &str = r#"mod routes;

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.unwrap();
    axum::serve(listener, routes::router()).await.unwrap();
}
"#;

/// Turns the frames of the `tour` scenario (`tour--NN_HOLD.png`, HOLD in hundredths of a second)
/// into an animated GIF at the window's size in points, and removes the frames. Each frame after
/// the first stores only the rectangle that changed, so the file stays small.
fn make_gif(dir: &Path, mut frames: Vec<String>, out: &Path) -> Result<(), String> {
    frames.sort();
    let mut encoder: Option<gif::Encoder<std::fs::File>> = None;
    let mut previous: Option<Vec<u8>> = None;
    for name in &frames {
        let path = dir.join(name);
        let hold: u16 = name
            .trim_end_matches(".png")
            .rsplit_once('_')
            .and_then(|(_, h)| h.parse().ok())
            .ok_or(format!("{name}: frames are named NN_HOLD"))?;
        let (w, h, rgba) = half_size(&path)?;
        let _ = std::fs::remove_file(&path);
        let enc = match &mut encoder {
            Some(e) => e,
            None => {
                let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
                let mut e = gif::Encoder::new(file, w as u16, h as u16, &[]).map_err(|e| e.to_string())?;
                e.set_repeat(gif::Repeat::Infinite).map_err(|e| e.to_string())?;
                encoder.insert(e)
            }
        };
        // The changed rectangle (the whole picture for the first frame).
        let (mut x0, mut y0, mut x1, mut y1) = (0, 0, w, h);
        if let Some(prev) = &previous {
            (x0, y0, x1, y1) = (w, h, 0, 0);
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) * 4;
                    if prev[i..i + 4] != rgba[i..i + 4] {
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x + 1);
                        y1 = y1.max(y + 1);
                    }
                }
            }
            if x1 <= x0 {
                (x0, y0, x1, y1) = (0, 0, 1, 1);
            }
        }
        let (cw, ch) = (x1 - x0, y1 - y0);
        let mut crop = Vec::with_capacity(cw * ch * 4);
        for y in y0..y1 {
            crop.extend_from_slice(&rgba[(y * w + x0) * 4..(y * w + x1) * 4]);
        }
        let mut frame = gif::Frame::from_rgba_speed(cw as u16, ch as u16, &mut crop, 1);
        frame.left = x0 as u16;
        frame.top = y0 as u16;
        frame.delay = hold;
        frame.dispose = gif::DisposalMethod::Keep;
        enc.write_frame(&frame).map_err(|e| e.to_string())?;
        previous = Some(rgba);
    }
    if encoder.is_none() {
        return Err("tour: no frames".into());
    }
    Ok(())
}

/// Reads an RGBA PNG and halves it (Retina pixels to points) by averaging each 2x2 block.
fn half_size(path: &Path) -> Result<(usize, usize, Vec<u8>), String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    if info.color_type != png::ColorType::Rgba {
        return Err(format!("{}: expected RGBA", path.display()));
    }
    let (sw, w, h) = (info.width as usize, info.width as usize / 2, info.height as usize / 2);
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                let px = |dx: usize, dy: usize| buf[((2 * y + dy) * sw + 2 * x + dx) * 4 + c] as u32;
                let v = px(0, 0) + px(1, 0) + px(0, 1) + px(1, 1);
                out[(y * w + x) * 4 + c] = ((v + 2) / 4) as u8;
            }
        }
    }
    // GIF has 1-bit transparency: the rounded corners become fully clear or fully opaque.
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = if px[3] < 128 { 0 } else { 255 };
    }
    Ok((w, h, out))
}
