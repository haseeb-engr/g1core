# Getting started: the first 10 minutes

You need a **Unitree G1 EDU** (the version with its own development computer) and a PC in the same network.

## 1. Connect to the robot (2 minutes)

Switch the robot on and wait until it has started. Then, on your PC:

```bash
ssh unitree@<robot's address>
```

- **With a network cable:** the address is usually `192.168.123.164`. Give your PC a free address in the same range, for example `192.168.123.51`.
- **Over WiFi:** use the address your router gave the robot.

The password is in the documents of your robot. If it still has the factory password, change it with `passwd`.

## 2. Install (3 minutes)

On the robot:

```bash
wget https://github.com/haseeb-engr/g1core/releases/latest/download/install.py
python3 install.py
```

It asks:

| Question | Advice |
|---|---|
| Name of this robot | Shown on the page. Helpful if you have several |
| Who may look at the live data? | **Only people with a code** is the careful choice. **Everybody in the network** is simpler in a lab you trust, but not encrypted |
| Show them the cameras too? | Only asked if everybody may look. Pictures can show people, so ask them first |
| Install new versions automatically? | **No:** the page tells you and you decide. **Yes:** the robot looks every hour |
| Say "G1 Core started"? | The robot then tells you after switching on that live data arrives |

At the end it says `Live data arrives from the robot` and shows what to open.

<details>
<summary>The robot has no internet?</summary>

On your PC, download all files of the [latest release](https://github.com/haseeb-engr/g1core/releases/latest) into a folder `g1core-release`. Then:

```bash
scp -r g1core-release unitree@<robot's address>:
ssh unitree@<robot's address>
python3 g1core-release/install.py --from g1core-release
```
</details>

## 3. Look (1 minute)

- **Everybody may look:** open `http://<robot's address>:8701`.
- **Only people with a code:** create one on the robot. It shows what to open and works once, for 10 minutes:

  ```bash
  cd ~/g1core && ./g1core --config g1core.toml pair "Anna"
  ```

  The browser warns about the certificate, because the robot made it itself. Compare the fingerprint before you go on.

![The g1core page](pictures/page.png)

| Top right | Meaning |
|---|---|
| **All good** | Live data, no alerts |
| **Warning** | See the card *Alerts* |
| **Old data** | The connection is slow or broken. Do not trust the values |

For a quick look in the terminal of the robot: `~/g1core/g1ctl status`

## 4. Use the data in your own program (3 minutes)

On your PC, with Python 3.8 or newer:

```bash
pip install "git+https://github.com/haseeb-engr/g1core#subdirectory=clients/python"
```

```python
from g1core import Robot

robot = Robot("http://<robot's address>:8701")
for msg in robot.subscribe(joints=5):
    print(msg.data["q"][3])        # angle of the left knee in radians
```

With codes, pair first; the command `pair` shows the line for Python. Then use `Robot("<name of the robot>")`.

More: [topics, cameras, hands and AI assistants](api.md), [ROS 2](../clients/ros2/README.md).

## Later

**Update:** the page shows when there is a new version. Press **Update** on the encrypted page (port 8743, with a code). For automatic updates, write `automatic = yes` in `~/g1core/update.ini`.

**Find out what went wrong:** under *Flight recorder*, download the file of that moment and open it with [Foxglove](https://foxglove.dev).

**Change settings:** edit `~/g1core/g1core.toml`, then `systemctl --user restart g1core`.

**Withdraw access:** `./g1core --config g1core.toml clients` lists people, and `./g1core --config g1core.toml revoke ID` withdraws it.

**Remove:**

```bash
python3 ~/g1core/install.py uninstall          # keeps settings and recordings
python3 ~/g1core/install.py uninstall --all    # removes everything
```

## If something does not work

| What you see | What to do |
|---|---|
| `Run this on the robot's own computer` | You are on your PC. Connect with `ssh` first |
| `no live data arrives` | Wait until the robot has started completely, then look at the page again |
| The page does not open | Is your PC in the same network? Try `~/g1core/g1ctl status` on the robot. Some company networks block connections between devices |
| It does not start with the robot | `sudo loginctl enable-linger unitree` |
| No picture from the camera | Another program may be using the camera. Only one can at a time |
| `No hand detected` | Your hand needs an [adapter](api.md#hands-and-grippers) |
| Anything else | The end of `~/g1core/run.log` gives the reason. Please open an [issue](https://github.com/haseeb-engr/g1core/issues), without passwords or codes |
