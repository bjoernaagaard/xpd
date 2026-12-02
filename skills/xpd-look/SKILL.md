---
name: xpd-look
description: >-
  Improve a dashboard, chart, table, or report by rendering it, looking at the picture, and
  fixing what you see. Use when the user asks to improve, polish, clean up, or fix how a
  dashboard, chart, table, or view looks, or says it looks bad or is hard to read. Not for a
  recorded rule review, which is `xpd charts`, `xpd tables`, or `xpd views`.
---

# Look at it, then improve it

The user wants the display to read better to a person. The rendered picture is the only
evidence. A rule list, a lint result, a checklist, or a book is not evidence, and a display
that passes all of them can still be bad. In this skill, leave `xpd charts`, `xpd tables`,
`xpd views`, and `xpd check` alone unless the user asks for them, and give what you saw in the
picture as the reason for every change.

## The loop

1. **Render what the user sees.** Run the real app, notebook, or script with the real data, at
   the size and theme the user views it in, and save an image of every page, tab, and state.
   Screenshot a Dash or web dashboard in a browser. Save a Plotly figure with
   `fig.write_image`, or write it to HTML and screenshot that. Save a Matplotlib figure with
   `savefig`. Write a table to HTML and screenshot it. With no browser, pass a self-contained
   HTML page to the host's `html_preview` when it has one, and look at the image it returns.
2. **Look before you read the code.** Open the image and read it as the person it was made
   for. Note what you see first, what the display is trying to say, and how long that takes to
   find. Then look for what gets in the way: text that is tiny, clipped, overlapping, or
   rotated, crowded or empty areas, things that are misaligned, colors that shout or mean
   nothing, numbers you have to work out in your head, and parts that need a legend or a
   second look to decode.
3. **Write down what is wrong, worst first.** Tie each problem to a place in the picture, such
   as "the legend covers the last three bars" or "the top row is four numbers with nothing to
   compare them to".
4. **Fix the worst problems in the code.** Keep the data and what the display says unchanged.
   Ask before you remove content or change which measures are shown.
5. **Render again and compare.** Put the old and new images side by side. Keep a change only
   when the new picture is better, and undo it when it is not. Go back to step 2 until a fresh
   look finds nothing worth fixing.
6. **Show the result.** Give the user the before and after images and say what changed in
   terms of what they will see. Embed an image with Markdown image syntax and its absolute
   path. Show an interactive page with the host's `html_render` when it has one.

## When you cannot render

Say so, with the error, and get a picture another way: fix the run, or ask the user for a
screenshot. A review from the code alone is a guess, so do not present one as the result.
