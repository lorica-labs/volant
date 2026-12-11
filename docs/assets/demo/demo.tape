# The README's demo, recorded by `just demo` once its containers and its tmux session are up.
Output docs/assets/demo.gif
Require tmux

Set Shell "bash"
Set FontSize 12
Set Width 2048
Set Height 1000
Set Padding 12
Set Framerate 15
Set TypingSpeed 0

Hide
Type "tmux -L volant-demo attach -t demo"
Enter
Sleep 1s
Show

Sleep 1s
Ctrl+G
Wait+Screen@10m /ansible-playbook: [0-9.]+ s/
Sleep 5s
