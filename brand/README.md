# The Seatmate brand

A seatmate sits beside you and remembers what was said. The look comes from a meeting table: green
felt, brass, ink, paper, and a warm light above it.

<p>
  <img src="icon.svg" width="140" alt="App icon" />
  <img src="mark.svg" width="96" alt="Logo on light" />
</p>

## Logo

The S is made of two equal halves, one for each side of the conversation. They reach for each other
and never touch, because Seatmate keeps the two sides apart. The green half, on top, is always you.

| File | For |
| --- | --- |
| `icon.svg` | App icon |
| `mark.svg`, `mark-dark.svg` | The logo alone, on light and on dark |
| `tray.svg` | Menu bar, in one colour |

Leave at least a quarter of its width free around it. Do not turn it, outline it, swap the colours
or close the gap.

In the app the logo is alive. While recording, each half lights up with its side's voice. While
Seatmate works, the halves take turns.

## Colours

| Name | Light | Dark | Means |
| --- | --- | --- | --- |
| Felt | `#23705a` | `#6fbf9f` | You |
| Brass | `#96590f` | `#dda45c` | The others |
| Lamp | `#c0332a` | `#f0695f` | Recording, or something is wrong |
| Ink | `#1b2224` | `#e8ebe8` | Text, main buttons |
| Paper | `#f6f7f5` | `#171b1c` | The table |
| Sheet | `#ffffff` | `#1e2324` | What you read |

Felt and brass are never decoration: they always say who is speaking. The exception is felt for
what is chosen, in progress or ready.

## Type

New York (`ui-serif`) for the name, titles and everything people said. San Francisco (`system-ui`)
for controls. Both come with macOS.

## Motion

Things arrive in 180 to 280 ms, move by a few pixels and then hold still. The longest is the ribbon
of voices, which unrolls in 700 ms when a meeting opens. Nothing moves for people who have asked
macOS to reduce motion.

## Words

Tagline: **Both sides of the meeting, written down on your own Mac.**

Short, plain and exact. Say what happened and what to do next. Promise nothing the tests do not
check.

## Making the pictures again

```sh
node brand/build.mjs
```

This draws the icons, the banner and the pictures in the main README. The screens are the real app
with made-up meetings, never real ones. It takes about half a minute. Stop `npm run dev` first.
