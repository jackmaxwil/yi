---
name: frontend
description: >
  Design and build interfaces that look intended, checked by looking at
  them. Use when making or restyling a web page, app screen, component,
  dashboard or chart, or when the user says a design looks bland, generic,
  cluttered or off. Do NOT use for drawing a quick picture in a reply, or
  for changes with nothing to see.
match_phrases: |
  ask: looks generic | looks bland | look better | ui design | restyle
  ask: dashboard design | design a page | style this page | improve the design
  ask: polish the ui | build a web page | landing page | redesign page
  ask: redesign screen | page is ugly | looks ugly | looks cluttered
  ask: make it pretty | build the ui | design the component | web component
  ask: improve the ui
near_miss: |
  What is on page 12 of the PDF?
  Add an index to the users table.
  The front end of the car is damaged.
  Which framework does this page use?
---

# frontend

`frontend` → what the project already looks like → one direction → build with real content → look at it → fix → look again

## Before any code

In a project that has a look, that look wins. Find its tokens, theme file,
components and two finished screens, and build from them. A second button
style is a bug.

With a blank page, settle three things in a few lines first:

- **Who and what for.** The one thing a person came to do. It gets the most
  weight on the screen; everything else gets less.
- **A direction.** A concrete one taken from the subject: "a printed
  timetable", "a lab notebook", not "clean and modern". Say what it means for
  type, colour, spacing and shape.
- **One thing worth remembering.** One, and the rest stays quiet for it.

If the direction is really the user's taste, show two or three small
versions that differ in structure, and let them point.

## The generic look

Some choices are what a page gets when nobody chose: a purple-to-blue
gradient, a centred headline over three equal cards with icons, everything
rounded and shadowed alike, the default font, an emoji for each heading,
grey text on a coloured panel, a card inside a card, everything fading in on
scroll. Each can be right. When you see one in your work, name the reason it
is there or change it.

## Building it

- **Words.** Real ones from the first draft: real names, prices, errors.
  Buttons say what happens ("Save draft", not "Submit"). Never invent a
  customer, a quote or a figure; mark a gap as a gap.
- **Type.** Two families at most, a few sizes with clear steps between them,
  lines of about 45 to 75 characters. Hierarchy from size and weight before
  colour. Columns of figures use tabular numerals.
- **Space.** One scale. Things that belong together sit closer than things
  that do not; uneven space on purpose is what makes a layout read.
- **Colour.** Neutrals plus one accent that means "act here". State never
  rests on colour alone. Dark mode is chosen, not inverted.
- **Layout.** Grid and flex, sized by content, no fixed heights around text.
  It works from 320 pixels wide up, and only a table or code scrolls sideways.
- **Motion.** Only to show what changed or where something went, under about
  300 ms, off when the person asked for reduced motion.
- **Charts.** Pick the form by the question: change over time is a line,
  comparison is bars from zero, a share of two or three parts one bar. Label
  lines directly instead of a legend, and title it with the finding.

Every part has all its states, and the missing ones are what people hit:
empty, loading, one, very many, very long, failed, disabled, offline.

## For everybody

Real elements first: a `button`, a `label` tied to its input, headings in
order. Everything works from the keyboard with focus you can see. Text
contrast is at least 4.5 to 1, large text 3 to 1. Touch targets are about 44
pixels. Images that carry meaning say it in words. A form keeps what was
typed when it fails, and puts the message beside the field.

## Look at it

Code that reads well can draw badly, so nothing is done until you have seen
it. Start the dev server in the background, then:

    import tempfile
    out = tempfile.mkdtemp()
    page = await yi.browser.open("http://localhost:5173", width=1280, height=800)
    await page.shot(path=f"{out}/wide.png", full=True)
    await page.resize(375, 812, 2)
    await page.shot(path=f"{out}/phone.png", full=True)
    wide = "document.documentElement.scrollWidth > innerWidth"
    print(await page.eval(wide), await page.errors())
    await page.close()

`read` both pictures and judge them as a stranger: what do you see first, and
is it the right thing? What is crowded, uneven, cut off, or the same as its
neighbour for no reason? Then try the states above, dark mode, and the
longest real word. Fix the worst thing, look again, and stop when the next
fix would be taste. The browser skill has the rest of `yi.browser`.

A picture is evidence of how it looks, not that it works: click through the
main path too (the verify skill).

## Report

Show the pictures, wide and narrow. Say the direction in one sentence, what
you tried it with, and what you did not check.
