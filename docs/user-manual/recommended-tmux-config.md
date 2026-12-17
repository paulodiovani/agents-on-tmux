## AOT Recommended TMUX Config

AOT works by running a nested Tmux session.

For better experience, use these settings to interact with the nested session from the parent.

### Send prefix to nested session

```tmux
bind-key C-b send-prefix
```

Then type `Ctrl + b` twice to run bindings in the nested session.
Update to your prefix, or preferred key.

### Detect Shift+Enter

```tmux
bind -n S-Enter send-keys Escape "[13;2u"
```

Binds `Shift + Enter` to its escape sequence, so it works on nested sessions.

### Tmux-nested key bindings

```tmux
# Tmux Nested
# from http://stahlke.org/dan/tmux-nested/

# go to nested tmux
bind -n M-S-up \
  set -q status "off" \; \
  set -q prefix C-a

# go to parent tmux
bind -n M-S-down \
  set -q status "on" \; \
  set -q prefix C-b
```

By typing `Shift + Alt + Up` you _go into_ the nested session, and by `Shift + Alt + Down` you _go back_ to parent.
This is a minimum config based on http://stahlke.org/dan/tmux-nested/ that hides the status bar instead of changing color.
Change the prefix and adjust to your needs.

### Window notifications

The TUI marks windows that need attention, one marker per window. When several apply,
bell wins over silence, and silence over activity.

#### Activity

```tmux
set-option -g monitor-activity on
set-option -g visual-activity off
set-option -g activity-action other
```

Marks windows with output from an inactive agent (`#` indicator in the TUI).

#### Bell

```tmux
set-option -g monitor-bell on
set-option -g visual-bell off
set-option -g bell-action other
```

Marks windows whose agent rang the terminal bell (`!` indicator in the TUI).

#### Silence

```tmux
set-option -g monitor-silence 60
set-option -g visual-silence off
set-option -g silence-action other
```

Marks windows with no output for 60 seconds, usually an agent waiting for input
(`~` indicator in the TUI). tmux leaves silence monitoring off by default.

The markers refresh when the window list is re-read (navigating, adding, closing or
renaming a window), not the moment tmux sets them.

### Mouse support

```tmux
set -g mouse on
set -g focus-follows-mouse on
```

Enables mouse interaction with the AOT TUI:

- Click on tabs to switch between Agents and Windows
- Click on window rows to select and focus them
- Hover over window rows to highlight them while the TUI pane is focused
- Scroll long lists

`focus-follows-mouse` is optional; it changes how the mouse and the TUI pane interact:

|                                          | `focus-follows-mouse on`                                           | `focus-follows-mouse off`                                   |
| ---------------------------------------- | ------------------------------------------------------------------ | ----------------------------------------------------------- |
| Hover over the TUI                       | Focuses the TUI pane and highlights the row under the pointer      | No highlight; the TUI keeps highlighting the focused window |
| Moving the pointer back to the main pane | Focuses the main pane; the highlight returns to the focused window | Nothing changes                                             |
| Clicks and scrolling                     | Work                                                               | Work; a click also focuses the pane                         |
| Keyboard input                           | Goes to whichever pane the pointer is over                         | Stays on the pane you focused, wherever the pointer is      |

Turn it on to browse the TUI by hovering. Turn it off if you don't want the focused pane to change whenever the pointer moves.

**Requirements:** `focus-follows-mouse` requires tmux 3.7 or later. Check your version with `tmux -V`. Older versions can still use `set -g mouse on` alone, which behaves like `focus-follows-mouse off`.
