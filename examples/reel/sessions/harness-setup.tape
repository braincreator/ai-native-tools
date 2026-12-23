# The setup the harness demo opens with: the agent's own commands, typed
# against reel's prompt model — no shell behind it, only what the tape
# itself types.
Set FontSize 20
Set TypingSpeed 25ms
Type "growo plan --from brief.md"
Enter
Sleep 1.2
Type "wrote plans/weekly.toml: 4 scenes, 38.0 s\nreveal on the chart, session in the terminal"
Enter
Hide
Type "git add plans/weekly.toml && git commit -m plan"
Show
Sleep 0.8
Ctrl+C
Sleep 0.4
