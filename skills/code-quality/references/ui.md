# Views and UI copy

Standard practice for a changed view and its copy, in any UI stack. The project's design-system doc, where it names one, sets the visual bar and supplies the tokens.

- Use the design system's tokens for color, spacing, radius and type, never a one-off value.
- Give each view a clear hierarchy: primary content stands out and secondary content recedes.
- Keep spacing even.
- Read the finished change as a first-time user, copy included.

## UI copy

Use these defaults when writing or reviewing UI copy. Where the project's design-system document differs, follow that document. If you depart from a default, explain why in the change description.

- Prefer copy that helps users understand the state, make a decision or act. Omit filler and repetition so users can find what matters quickly.
- Prefer short, specific words users recognize so they can understand the copy on first reading.

### Elements

- **Confirmation.** Prefer to show the details users need at the point of confirmation so they can catch mistakes before accepting. Use the body for material values, affected items or consequences that the title and controls leave open.
- **Empty state.** Prefer a plain state line when a blank area would leave users unsure what it means. The line can stand on its own. Add an action when it helps the user move forward.
