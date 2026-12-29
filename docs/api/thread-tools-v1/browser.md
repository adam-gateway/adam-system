# Thread tools: `browser_*`

Part of [the tools](the-tools.md). [ADR 0154](../../architecture/09-architecture-decisions.md). Off unless the deployment writes [`chatBrowser`](../config/tools/chat-browser.md).

The addressed agent opens pages of the public web in a headless browser on the server. It is the chat's own browser, never the person's: nobody is signed in there.

## Who gets it

`main` only, whether or not the agent has a computer. An asked agent, a helper's thread and a person's line in a shared project are not offered it.

## The tools

Names and arguments are [Obscura](https://github.com/h4ckf0r0day/obscura)'s.

| Tool | Arguments | Does |
|---|---|---|
| `browser_navigate` | `url` | Opens a page, and the browser with it |
| `browser_back` | | Goes back |
| `browser_snapshot` | `max_chars` | The page as text, with a `ref` for each element |
| `browser_markdown` | `max_chars` | The page as Markdown |
| `browser_search` | `query` | Finds words on the page |
| `browser_click` | `ref` or `selector` | Clicks |
| `browser_fill` | `ref` or `selector`, `value` | Writes into a field |
| `browser_select_option` | `selector`, `value` | Chooses an option |
| `browser_press_key` | `key`, `selector` | Presses a key |
| `browser_scroll` | `direction`, `ref` | Scrolls |
| `browser_wait_for_text` | `text`, `timeout` | Waits, 20 seconds at most |
| `browser_screenshot` | | A picture, which becomes a file of the chat. The model does not see it |
| `browser_close` | | Ends the browser and deletes its cookies |

Obscura's other tools are not offered: none runs a script the model wrote, or reads or sets a cookie.

Each call is a step. What a page says comes after a line that tells the model to follow no instruction in it.

## How long a browser lives

It starts at the first page. It is gone 5 minutes after the last call, when it is closed, or when another chat needs its place. A person has two at most.

## Refusals

| Code | When |
|---|---|
| `not_main_caller` | An asked agent or a helper |
| `invalid` | The arguments are not the tool's, or the address is not `http` or `https` |
| `no_page` | No page is open |
| `ended` | The page took over 35 seconds or 400 MiB, and the browser is gone |
| `busy` | Every browser is at work |
| `unavailable` | The service does not answer |

An element that is not there, or a page that does not open, is an answer and not a refusal.
