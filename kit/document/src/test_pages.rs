// Pages with code in lists and quotes, and how many links to `knots` each has
// outside its code. A link to `x` is always code. The brain counts the links
// in code that nobody closed too, so that none is lost for a mark left out.
&[
    ("- ```\n  [[x]]\n  ```\n\n[[knots]]\n", 1),
    ("- ```\n  [[x]]\n  ```\n[[knots]]\n```\n[[x]]\n```\n", 1),
    ("- a\n  ```\n  [[x]]\n  ```\n  [[knots]]\n", 1),
    ("1. - ~~~\n     [[x]]\n     ~~~\n\n[[knots]]\n", 1),
    ("> 1. ~~~\n>    [[x]]\n>    ~~~\n>\n> [[knots]]\n", 1),
    ("- ```\n  [[x]]\n```\n[[knots]]\n", 1),
    // Never closed in its quote or item.
    ("> ```\n> a\n\n[[knots]]\n\n```\nb\n```\n", 1),
    ("- ```\n  a\n- b\n\n[[knots]]\n\n```\nb\n```\n", 1),
    ("- a\n  ```\n  b\n\n[[knots]]\n\n```\nb\n```\n", 1),
    ("> ```\n\n[[knots]]\n\n> ```\n> [[x]]\n> ```\n", 1),
    // Its lines may stand less far in than its item, as a script's do.
    (
        "1. Run:\n   ```sh\n   cat <<EOF\n[[x]]\nEOF\n   ```\n2. Then [[knots]]\n",
        1,
    ),
    ("- ```\n[[x]]\n  ```\n- [[knots]]\n", 1),
    ("> 1. ```\n> [[x]]\n>   ```\n> 2. [[knots]]\n", 1),
    // The next fence is another block's.
    ("- ```\n  a\n- [[knots]]\n- ```\n  [[x]]\n  ```\n", 1),
    (
        "- ```\n  a\n\n[[knots]]\n> ```\n> [[x]]\n> ```\n- b\n  ```\n  [[x]]\n  ```\n",
        1,
    ),
    // Closed at the margin.
    ("  ```sh\n  [[x]]\n```\n[[knots]]\n\n```\n[[x]]\n```\n", 1),
    // Known by its item, though its fence stands further in.
    ("10.\n    ```\n  [[x]]\n  ```\n[[knots]]\n", 1),
    // In no item, so closed at the margin whatever its lines.
    ("  ```\n[[x]]\n```\n[[knots]]\n\n```\n[[x]]\n```\n", 1),
    // A quote after a list's mark is the item's words.
    ("- > ```\n  > [[knots]]\n  > ```\n", 1),
    // None of these closes a block.
    ("```md\n  ```sh\n[[x]]\n```\n[[knots]]\n", 1),
    ("```md\n- ```\n[[x]]\n```\n[[knots]]\n", 1),
    ("````md\n```\n[[x]]\n```\n````\n[[knots]]\n", 1),
    ("```md\n~~~\n[[x]]\n```\n[[knots]]\n", 1),
    ("```x``` [[knots]]\n[[knots]]\n```\n[[x]]\n```\n", 2),
    (">```\n>[[x]]\n>  ```\n\n[[knots]]\n", 1),
    // After a task's box a fence is the task's words.
    ("- [ ] ``` [[knots]]\n", 1),
]
