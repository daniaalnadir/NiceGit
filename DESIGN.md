---
name: NiceGit website
description: A free, fast, native Git client, presented as a rack of seed packets.
colors:
  cream: "#fff4e0"
  kraft: "#ecd6b0"
  ink: "#14301f"
  ink-soft: "#3d5546"
  sun: "#f7c548"
  straw: "#fbe7a6"
  classic: "#4cc98a"
  classic-deep: "#0f5a35"
  blossom: "#f7a0c4"
  blossom-deep: "#7d1544"
  mint: "#6fdcbc"
  mint-deep: "#075c48"
  mint-course: "#d8f6ea"
  lavender: "#bda8f7"
  lavender-deep: "#47289e"
  lavender-course: "#e7defd"
  peach: "#ffb385"
  peach-deep: "#7a3209"
  peach-course: "#ffe3cf"
  sky: "#86cdf5"
  sky-deep: "#08507f"
  sky-course: "#dbeffc"
typography:
  variety:
    fontFamily: "Calistoga, Iowan Old Style, Georgia, serif"
    fontSize: "clamp(4.4rem, 12vw, 10.5rem)"
    fontWeight: 400
    lineHeight: 0.9
    letterSpacing: "-0.03em"
  headline:
    fontFamily: "Calistoga, Iowan Old Style, Georgia, serif"
    fontSize: "clamp(2rem, 3.6vw, 3rem)"
    fontWeight: 400
    lineHeight: 1.08
    letterSpacing: "-0.015em"
  tagline:
    fontFamily: "Calistoga, Iowan Old Style, Georgia, serif"
    fontSize: "clamp(1.8rem, 3vw, 2.6rem)"
    fontWeight: 400
    lineHeight: 1.05
    letterSpacing: "-0.01em"
  title:
    fontFamily: "Calistoga, Iowan Old Style, Georgia, serif"
    fontSize: "1.35rem"
    fontWeight: 400
    lineHeight: 1.08
    letterSpacing: "-0.01em"
  body:
    fontFamily: "Figtree, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "17px"
    fontWeight: 400
    lineHeight: 1.6
  label:
    fontFamily: "Figtree, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
    fontSize: "0.9rem"
    fontWeight: 700
    lineHeight: 1
  mono:
    fontFamily: "ui-monospace, SF Mono, Menlo, Consolas, monospace"
    fontSize: "0.88em"
    lineHeight: 1.55
rounded:
  seal: "6px"
  window: "16px"
  packet: "18px"
  packet-large: "28px"
  pre: "12px"
  pill: "999px"
spacing:
  gutter: "28px"
  gutter-narrow: "18px"
  course: "104px"
  section: "112px"
  column-gap: "64px"
components:
  button-primary:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.cream}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "0 22px"
    height: "50px"
  button-ghost:
    backgroundColor: "transparent"
    textColor: "{colors.ink}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "0 22px"
    height: "50px"
  nav-link:
    textColor: "{colors.ink}"
    rounded: "{rounded.pill}"
    padding: "8px 12px"
  nav-download:
    backgroundColor: "{colors.ink}"
    textColor: "{colors.cream}"
    rounded: "{rounded.pill}"
    padding: "8px 12px"
  facts-chip:
    textColor: "{colors.ink}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "6px 12px"
  packet-platform:
    textColor: "{colors.ink}"
    rounded: "{rounded.packet}"
    padding: "40px 28px 26px"
  packet-back:
    backgroundColor: "{colors.kraft}"
    textColor: "{colors.ink}"
    rounded: "{rounded.packet-large}"
    padding: "56px"
  code-block:
    backgroundColor: "{colors.cream}"
    textColor: "{colors.ink}"
    typography: "{typography.mono}"
    rounded: "{rounded.pre}"
    padding: "16px 18px"
---

# Design System: NiceGit website

> **Scope.** This file describes the project website in `site/` (`index.html`, `guide.html`, `style.css`), served on GitHub Pages. It does not describe the desktop app's egui interface; the app's colour themes live in `rust/crates/nicegit/src/theme.rs`, and the website's variety hues follow them.

## Overview

**Creative North Star: "The Seed Packet Rack"**

NiceGit's site is a rack of seed packets on cream card stock. Each of the app's colour themes is a variety with its own flat, saturated packet front; the app shows through a die-cut window in the packet; the version is a lot number stamped on the face; and the facts a careful developer wants before installing are printed densely on a kraft packet back. The visitor picks the packet for their system and tears it open.

The world is light, colourful, and printed rather than glowing. It refuses the dark developer-tool hero with a single green accent: colour comes from six varieties at once, and depth comes from paper sitting on paper, not from neon or glass. One focal object owns each screen: the open hero packet, then one full-width course per feature, then the packet back, then the rack of download packets.

Display type is Calistoga, a soft, heavy, rounded display serif that reads as packet lettering; body text is Figtree. (The direction contract named a rounded slab; the shipped face is Calistoga, which is the record.)

**Key Characteristics:**
- Cream card stock ground, deep forest ink, six saturated variety faces each paired with a deep shade for text and edges.
- Packets: flat colour face, crimped top seal, rounded base, a soft paper lift.
- Real app screenshots shown through cream-framed die-cut windows, never mocked UI.
- Full-width horizontal courses, one variety per course.
- The variety name "NiceGit" at monumental size.

## Colors

Cream paper and forest ink carry every surface; the six varieties are the colour, each used as a face with its own deep shade for anything printed on it.

### Primary
- **Forest Ink** (#14301f): all body text, headings on cream, primary buttons, the sticky header's Download pill, the footer ground, focus outlines, and the current-system outline.
- **Soft Ink** (#3d5546): secondary text on cream: the demo note, the guide's table of contents and lead.

### Varieties (one face and one deep shade each)
- **Classic** (#4cc98a / deep #0f5a35): the Linux download packet; the default packet face.
- **Blossom** (#f7a0c4 / deep #7d1544): the hero packet, the macOS download packet, the guide's screenshot frames and title.
- **Mint** (#6fdcbc / deep #075c48), course ground **Mint Course** (#d8f6ea): the staging feature course.
- **Lavender** (#bda8f7 / deep #47289e), course ground **Lavender Course** (#e7defd): the history feature course.
- **Peach** (#ffb385 / deep #7a3209), course ground **Peach Course** (#ffe3cf): the rewrite-history feature course.
- **Sky** (#86cdf5 / deep #08507f), course ground **Sky Course** (#dbeffc): the themes course and the Windows download packet.

### Neutral
- **Cream Card Stock** (#fff4e0): the page ground, the frame of every screenshot window, code-block grounds, and text on ink.
- **Kraft** (#ecd6b0): the packet back, with a fine 6px dot grain.
- **Straw** (#fbe7a6): the download section's ground and the guide's note boxes.
- **Sun** (#f7c548): text selection only.

### Named Rules
**The Face and Deep Rule.** Every variety is a pair: the light face fills the packet or course, and its deep shade sets the heading, figcaption, stamp, and dashed rules printed on it. A packet sets `--face` and `--deep` through its variety class (`.blossom`, `.sky`, ...); nothing on a packet uses another variety's deep shade.

**The One Variety per Course Rule.** A full-width course carries exactly one variety: its pale course ground, its deep-shade heading, and a packet of the same variety showing the app in that theme.

## Typography

**Display Font:** Calistoga (self-hosted in `site/fonts`, weight 400 only), falling back to Iowan Old Style and Georgia. Soft, heavy, rounded packet lettering, always weight 400 with tight negative tracking.
**Body Font:** Figtree (self-hosted variable, 300 to 900), falling back to the system UI stack. Friendly, clear, set at 17px.
**Mono:** the system monospace stack, at 0.88em, for commands and file types.

### Hierarchy
- **Variety** (Calistoga 400, clamp(4.4rem, 12vw, 10.5rem), line-height 0.9, -0.03em): the product name on the hero packet only, in the packet's deep shade.
- **Tagline** (Calistoga 400, clamp(1.8rem, 3vw, 2.6rem), 1.05): the hero's one-line promise.
- **Headline** (Calistoga 400, clamp(2rem, 3.6vw, 3rem), 1.08, -0.015em, balanced wrapping): section and course headings. The download heading runs larger (clamp(2.4rem, 5vw, 4rem)); the guide's h1 is clamp(2.4rem, 5vw, 3.6rem).
- **Title** (Calistoga 400, 1.35rem): h3s, packet figcaptions (1.15rem), the facts table's row heads (1rem), platform names (2.2rem).
- **Body** (Figtree 400, 17px, 1.6, pretty wrapping): running text, measured at 34ch in the hero, 46ch in courses, 74ch in the guide.
- **Label** (Figtree 700, 0.9rem): buttons (1rem), fact chips, the "Your system" badge; the lot stamp's "Version" word is 0.7rem uppercase at 0.1em as part of the stamp.

### Named Rules
**The Printed Name Rule.** The display face appears only at weight 400; emphasis comes from size and the variety's deep shade, never from a bolder cut or a different family.

## Layout

A single centred column, `.wrap`, at most 1200px wide with 28px gutters (18px under 560px). Sections run full width as horizontal courses: 104px vertical padding for the hero and feature courses, 112px for the facts and download sections (72px and 80px under 560px). Feature courses are two columns, text against a packet at 0.8fr to 1.4fr with a 64px gap, alternating sides (`.flip`). The packet back is two columns with a 64px gap; download packets are a three-column grid with a 28px gap. The guide is a 210px sticky table of contents beside a 74ch document.

Breakpoints: at 1020px every two- and three-column grid collapses to one and the hero rack drops to two fanned packets; at 760px the header keeps only the Download pill and the guide's contents run inline; at 560px the rack keeps one packet, the lot stamp shrinks, and the tear-strip buttons go full width. The sticky header is 64px tall, and anchored sections clear it with a 72px scroll margin.

## Elevation & Depth

Paper on paper. Packets and the packet back share one soft lift that reads as card stock resting on a surface; nothing glows and nothing floats on glass, except the sticky header's translucent cream bar.

**Shadow Vocabulary**
- **Lift** (`0 2px 0 rgba(20, 48, 31, 0.08), 0 18px 40px -12px rgba(20, 48, 31, 0.32)`): every packet, the packet back, and the guide's screenshot frames.
- **Button lift** (`0 10px 24px -10px rgba(20, 48, 31, 0.7)`, rising to `0 16px 30px -12px rgba(20, 48, 31, 0.75)` on hover): the primary button only.
- **Die-cut window** (`inset 0 3px 8px rgba(20, 48, 31, 0.28), 0 0 0 2px` deep shade at 30%): the hero's screenshot window, recessed into the packet.

Packets lean slightly: fanned rack packets rotate up to 15 degrees, feature packets 0.8 degrees, and a hovered download packet lifts 6px and tips 1 degree.

### Named Rules
**The Paper Lift Rule.** Depth is one soft ink-tinted lift under paper objects; tinted with forest ink, never neutral black, and never a hard offset block.

## Shapes

Packets are asymmetric: a tight sealed top (6px; 4px on mini packets, 8px on the hero) and a rounder base (18px; 28px on the hero and packet back; 14px on mini packets). The crimp along the top seal is a 10px row of 14px zigzag teeth drawn in the face colour. Screenshot windows are framed in a 5 to 6px cream border with 10 to 16px corners. Buttons, nav links, and chips are full pills. Rules on packets are 2px dashed lines in the deep shade at 45% (the tear strip and platform file types); rules on the packet back are solid ink. List bullets in courses are small leaf shapes (a rotated 9px square with one sharp corner) in the deep shade. The version is a circular double-ruled stamp rotated -12 degrees with multiply blending.

## Components

### Buttons
Ink pills that read as the packet's tear strip.
- **Primary** (`.button.primary`): ink ground, cream text, Figtree 700 1rem, 50px minimum height, 0 22px padding, 2px ink border, the button lift. Hover rises 2px and deepens the lift; active presses 1px down. Motion is 160ms on `cubic-bezier(0.2, 0.8, 0.2, 1)`.
- **Ghost** (`.button.ghost`): transparent with a 2px ink border and ink text; hover fills with ink at 7%.
- Buttons sit in the **tear strip** (`.tear`), above a 2px dashed rule in the deep shade.

### Navigation
A 64px sticky header in translucent cream (92%) with a saturate-and-blur backdrop and a 1.5px ink rule at 12%. The brand pairs the app icon with "NiceGit" in Calistoga 1.3rem. Links are Figtree 600 0.95rem pills (8px 12px); hover fills ink at 7%, the current page at 9%. The final link is the **Download pill**, ink with cream text.

### Fact chips
Pills (6px 12px, Figtree 700 0.9rem) on white at 55% with a 1.5px border in the deep shade at 35%, used for the hero's at-a-glance facts.

### Packets (signature)
The core object. A `.packet` with a variety class gets a flat face, the crimped seal, the asymmetric corners, and the lift.
- **Hero packet:** two-column grid, the variety name across the top, text and tear strip beside a die-cut window showing the Blossom screenshot, with the lot stamp at top right. Four mini packets fan behind it.
- **Window packet** (feature courses): a figcaption naming the variety in Calistoga at top left, and a cream-framed crop of the screenshot positioned with `--ar`, `--w`, `--x`, `--y`.
- **Platform packet** (download): a link card with the system name in Calistoga 2.2rem in the deep shade, requirements, and file types under a dashed rule. The visitor's detected system gets a 4px ink outline offset 6px and an ink "Your system" pill tipped 3 degrees.

### Lot stamp
The version as a 112px circular stamp (84px on phones): 3px border plus a 1.5px outline offset 4px, in the deep shade, rotated -12 degrees, multiply-blended, with the version in tabular Calistoga 1.5rem. It stamps in with a 420ms scale after the rack rises.

### Packet back
The facts section: kraft with dot grain, 56px padding, 8px/28px corners, the lift. A head row over a 3px ink rule, then a facts table (row heads in Calistoga, rows ruled in ink at 22%) beside a care list.

### Code blocks
Cream ground, 2px ink border, 12px corners, 16px 18px padding, horizontal scroll. Inline code in the guide sits on ink at 7% with 6px corners.

### Motion
Rack packets rise 90px on a 900ms `cubic-bezier(0.16, 1, 0.3, 1)` with 120ms to 360ms staggers; the lot stamp follows at 700ms. All entrance motion and smooth scrolling sit behind `prefers-reduced-motion: no-preference`.

## Do's and Don'ts

### Do:
- **Do** set every surface on Cream Card Stock (#fff4e0) with Forest Ink (#14301f) text, and bring colour in only through variety packets and courses.
- **Do** pair each variety's face with its own deep shade through `--face` and `--deep`; headings, figcaptions, stamps, and dashed rules on a packet use that deep shade.
- **Do** show the real app, rendered from the synthetic demo repository, in the variety's own theme inside a cream-framed window, and keep the note that its people and commits are made up.
- **Do** give each feature its own full-width course in one variety, alternating text and packet sides.
- **Do** use the one paper lift (`0 2px 0 rgba(20, 48, 31, 0.08), 0 18px 40px -12px rgba(20, 48, 31, 0.32)`) for paper objects.
- **Do** keep Calistoga at weight 400 and Figtree for everything readable at length.
- **Do** keep entrance motion behind `prefers-reduced-motion: no-preference`.

### Don't:
- **Don't** build a dark developer-tool hero with a single green accent; the world is light, printed, and many-coloured.
- **Don't** invent numbers, testimonials, benchmarks, or user counts for packets, stamps, or the packet back.
- **Don't** put more than one variety's colour into a single course or packet.
- **Don't** add hard offset block shadows, glows, or glass panels; depth is the soft ink-tinted paper lift.
- **Don't** add small uppercase labels above headings; the only uppercase label is the word inside the lot stamp.
- **Don't** use glyph or emoji icons; the shapes in this world are drawn (crimps, leaves, stamps, dashed tear lines).
