---
description: Install Switchboard on one computer, add the others with one line each, open the app, and answer a Claude Code chat from another computer.
---

# Quickstart

<p class="sb-meta">Last validated: Nov 23, 2026</p>

This page is for a first install. You install Switchboard on one of your computers, add the computers that run
Claude Code, open the app, and answer a chat that runs on another computer. It takes about ten minutes.

## How it works

One of your computers, called the home computer, runs Switchboard itself and keeps the board, the list of every
chat. Each computer that runs Claude Code gets a helper, a small program that reports its chats to the home
computer. The app shows the board and sends back what you type.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/quickstart-flow.svg"
<figcaption>Figure 1. Three steps set Switchboard up, on the top row. Three more carry a question to you and your
answer back, on the bottom row.</figcaption>
</figure>

1. You install Switchboard on the home computer.
2. You paste one line on each computer that runs Claude Code. Its helper links to the home computer.
3. You open the app on the computer in front of you. The app finds the home computer.
4. A chat on another computer asks a question. Its helper reports it, and the board moves the chat to
   <span class="sb-pill need">Needs you</span>.
5. You answer on the board.
6. The home computer passes your answer to the chat, on the computer where it runs.

## Get started

### Prerequisites

- A home computer: a Mac or a Linux computer that stays on, such as a desktop that never sleeps. If you have
  only one computer, it's the home computer too.
- An agent on the computer that will run the chat. You can [install and sign in](chats.md#your-first-chat-with-each-agent) from the app later. The example uses Claude Code.
- All of them on the same home network, or on Tailscale, a private network between your own devices.

The terminal command below uses Bash, curl and tar. The installer brings its own Python. A computer where that build doesn't run needs Python 3.9 or newer. See
[Install Switchboard](install.md#what-you-need).

### Install Switchboard on your home computer

=== "macOS"

    Open Terminal on the home computer and run:

    ```sh
    curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
    ```

=== "Linux"

    Open a terminal on the home computer and run:

    ```sh
    curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
    ```

    If you choose to start the server at login and use systemd, you can keep it running after logout with this optional command:

    ```sh
    sudo loginctl enable-linger $USER
    ```

=== "Windows"

    A Windows home computer needs the server kit for terminals and linking by code.
    A plain source checkout supports adding computers over SSH only. For this quickstart, use a Mac or a Linux computer as the home computer and add your Windows
    PC in a later step. To use Windows anyway, see [Install Switchboard](install.md#a-windows-server).

The installer checks the computer, installs Switchboard for your account only, and starts it. It doesn't need an
administrator password. Then it starts first-run setup in the same window.

### Pick the home computer's address

When asked whether to start the server at login, Enter leaves it off. After a restart run
`~/.local/bin/switchboard start` on the home computer if you left it off.
For **Connection**, choose **Same network** for local device pairing or **Choose later** to keep the current choice.

Setup then asks which address your other devices use to reach the home computer. It lists the addresses it
found: the computer's address on your network, its Tailscale name when Tailscale is running, and its own name.

- Pick the address on your network if every device stays at home.
- Pick the Tailscale name if you also want to reach the board away from home.

### Add your computers

At **Your computers**, choose **Done** if you only want chats on the home computer.
Otherwise follow these steps. If you close setup, run `~/.local/bin/switchboard setup` on the home computer to return.

1. Choose **Add a computer with a code**. Setup prints a code and one line for each system, then waits.
2. On the computer you are adding, paste the line for its system.

    === "macOS"

        In Terminal:

        ```sh
        curl -fsSL http://192.0.2.10:8131/install-agent.sh | bash -s -- --server 192.0.2.10 --code ABC234
        ```

    === "Linux"

        In a terminal:

        ```sh
        curl -fsSL http://192.0.2.10:8131/install-agent.sh | bash -s -- --server 192.0.2.10 --code ABC234
        ```

    === "Windows"

        In PowerShell:

        ```powershell
        & ([scriptblock]::Create((iwr -UseBasicParsing http://192.0.2.10:8131/install-agent.ps1).Content)) -Server 192.0.2.10 -Code ABC234
        ```

    Copy the line from setup, not from this page. Setup fills in your home computer's address in place of
    `192.0.2.10` and a real code in place of `ABC234`.

3. Wait for setup to say **Linked**, with the computer's name.
4. Choose **Add a computer with a code** again for the next computer, or **Done**.

A code works once, for 10 minutes.

The installer adds the home computer itself, so its own chats show on the board. If they don't, run
`~/.local/bin/switchboard link` there.

Setup then asks for each computer's Claude folder, the folder where new chats start. Press ++enter++ to take
the home folder, or type a number to open a folder first.

### Leave the optional settings off, or pick some

Setup ends with the optional settings. They're all off, and ++enter++ leaves them off. Type `c` if you want to go
through them. You can change them later in **Settings**.

### Get the app

Download the app for the computer in front of you from the
[latest release](https://github.com/nicglazkov/switchboard/releases/latest).

=== "macOS"

    Open `Switchboard-<version>.dmg` and double-click **Install Switchboard**.

=== "Linux"

    Unpack `Switchboard-linux-x86_64.tar.gz` and run `Switchboard` from the folder.

=== "Windows"

    Run `Switchboard-Setup-<version>.exe`. If Windows says **Windows protected your PC**, select **More info**,
    then **Run anyway**.

On the same network as the home computer, the app finds it and connects. If it doesn't, choose **Connect by address** and enter the address you picked in setup, such as `http://192.0.2.10:8130`. Replace `192.0.2.10` with
your home computer's address.

See [The apps](apps.md).

### Start a chat and answer it

If you need Claude Code, Codex or Antigravity, follow [Your first chat with each agent](chats.md#your-first-chat-with-each-agent).
For the Claude Code example, first check that it is signed in on the computer you want to use.

1. Press ++n++ on the board to open **New chat**.
2. Under **Computer**, pick an online computer, which can be the home computer itself.
3. Write a first message that makes Claude ask something, such as "Ask me which language to use, then write
   hello world in it."
4. Select **Start**.

The chat shows on the board in <span class="sb-pill run">Working</span>. When Claude asks its question, the chat
moves to <span class="sb-pill need">Needs you</span>. Select the button on its card to answer. Your answer goes
to the selected chat, and the chat moves back to **Working**.

See [Answer from the board](features/answer-from-the-board.md).

## Next steps

- [Pair a phone](features/pair-a-phone.md) if you already have a phone build. Neither app has a public download yet.
- [Update the app, server and helpers](updates.md).
- [Remove the app](apps.md#remove-the-app) or [uninstall the home server](install.md#uninstalling).

- [The board](board.md): what the columns and cards mean.
- [Chats and what they cost](chats.md): what a reply costs.
- [Terminals](terminals.md): open a chat's terminal.
- [Install Switchboard](install.md#away-from-home): reach the board away from home.
- [Troubleshooting](troubleshooting.md): fix a problem.
