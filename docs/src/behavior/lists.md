# Lists

Use bullet or numbered lists to organize paragraphs. Each item can contain formatted text and line breaks. Nested lists and items containing multiple paragraphs are not supported yet.

## Create or change a list

Select paragraphs and choose **Bullet list** or **Ordered list**. Each paragraph becomes an item. With no selection, only the current paragraph is used.

Inside a list, either control changes the whole list, even if only a few items are selected. Choosing the same type again leaves the list as it is. Use **Remove list** to remove its formatting.

New numbered lists start at 1. You can change the starting number for the whole list. Numbers update automatically when you add or remove items.

## Remove list formatting

Choose **Remove list** to turn the current item into a normal paragraph. To remove several items from a list, select them first. Their text and formatting are kept.

The items before and after the removed section remain lists. The later numbered list keeps its original numbers:

```text
Before:                  Remove list from B:

7. A                     7. A
8. B
9. C                     B

                         9. C
```

## Enter and Shift+Enter

**Enter** starts a new item. If the cursor is in the middle of an item, the text after it moves to the new item:

```text
Before:                  After Enter:

1. Hello |world           1. Hello
                         2. |world
```

At the start of an item, Enter leaves an empty item above it. At the end, it adds an empty item below it.

**Enter in an empty item** turns that item into a normal paragraph, letting you leave the list. Any items below it remain a separate list with their original numbers.

**Shift+Enter** adds a line break within the current item, without a new bullet or number:

```text
Before:                  After Shift+Enter:

1. Hello |world           1. Hello
                            |world
```

## Backspace and Delete

When text is selected, Backspace and Delete remove the selection. Otherwise, their behavior depends on the cursor position:

| Cursor position | Key | Result |
| --- | --- | --- |
| Start of the first item | Backspace | Turn that item into a normal paragraph |
| Start of any later item | Backspace | Join it to the previous item |
| End of an item with another item below | Delete | Join the next item to it |
| End of the last item, followed by a normal paragraph | Delete | Join that paragraph to the last item |
| Start of a normal paragraph immediately after a list | Backspace | Join the paragraph to the last item |

Joining items does not insert a space or line break:

```text
Before:                  After Backspace:

1. Hello                 1. Hello|world
2. |world
```

Word deletion follows the same rules at these boundaries. Inside an item, it deletes words normally.

### Between separate lists

Separate lists do not merge automatically.

Pressing Delete at the end of the first list does nothing. Pressing Backspace at the start of the second list turns its first item into a normal paragraph.

If an empty paragraph separates the lists, Backspace at its start removes that paragraph. The lists still remain separate.

Delete at the end of a list also does not pull in a following heading, code block, or quote.

## Select and replace text

You can select text across items in the same list, then delete it or replace it by typing or pasting. The text on either side joins together.

For example, selecting from after `a` to before `d`, then typing `X`:

```text
Before:                  After:

1. ab                    1. aX|d
2. cd
```

Deleting all item content leaves one empty item. Press Enter to turn it into a normal paragraph.

You can also select from a paragraph into a list, or from one list into another. In the example below, select from just after `ab` to just before `gh`, then type `X`. The two pieces of text join in item 3. Item 21 still belongs to the second list, so it keeps its number:

```text
Before:                  After:

 3. abcd                  3. abX|gh

20. efgh                 21. tail
21. tail
```

## Paste

Pasting multiple lines creates list items. The text after the cursor moves to the end of the last pasted line:

```text
Before:                  Paste:         After:

1. A|B                   x              1. Ax
                         y              2. y|B
```

Blank lines are kept as empty items. Pasting a newline into an empty item creates another item rather than leaving the list.

## Input methods

If you use an input method, you can start typing over a selection even when it [extends beyond the list](./#selections-across-blocks). As you type in a list item, each new line appears as another item. Cancel and the original text comes back. If you confirm instead, a single Undo brings it back.

## Numbers, selection, and undo

Click a bullet or number to place the cursor at the start of its item. Bullets and numbers are not selected or copied with the text. When text wraps, each line aligns with the text above it.

Use Up and Down to move between lines. Hold Shift to extend the selection.

A multiline paste is one edit: Undo removes all the pasted lines together, and Redo puts them back.

Numbered lists accept starting numbers from 1 to 4,294,967,295. The last item's number must also fit in that range. An edit that would exceed it leaves the document unchanged.
