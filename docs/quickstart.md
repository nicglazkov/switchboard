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
- Claude Code, installed and signed in, on each computer where you want chats.
- All of them on the same home network, or on Tailscale, a private network between your own devices.

The installer brings its own Python. A computer where that build doesn't run needs Python 3.9 or newer. See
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

    Linux stops your services when you log out. To keep Switchboard running, run this once:

    ```sh
    sudo loginctl enable-linger $USER
    ```

=== "Windows"

    A Windows PC can be the home computer, but it does less: it has no chat terminals, and it adds computers
    only over ssh. For this quickstart, use a Mac or a Linux computer as the home computer and add your Windows
    PC in a later step. To use Windows anyway, see [Install Switchboard](install.md#a-windows-server).

The installer checks the computer, installs Switchboard for your account only, and starts it. It doesn't need an
administrator password. Then it starts first-run setup in the same window.

### Pick the home computer's address

Setup first asks which address your other devices use to reach the home computer. It lists the addresses it
found: the computer's address on your network, its Tailscale name when Tailscale is running, and its own name.

- Pick the address on your network if every device stays at home.
- Pick the Tailscale name if you also want to reach the board away from home.

### Add your computers

Setup's second question is **your computers**.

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
`switchboard link` there.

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

On the same network as the home computer, the app finds it and connects. If it doesn't, choose **Type an
address** and enter the address you picked in setup, such as `http://192.0.2.10:8130`. Replace `192.0.2.10` with
your home computer's address.

See [The apps](apps.md).

### Start a chat and answer it

1. Press ++n++ on the board to open **New chat**.
2. Under **Computer**, pick a computer other than the one in front of you.
3. Write a first message that makes Claude ask something, such as "Ask me which language to use, then write
   hello world in it."
4. Select **Start**.

The chat shows on the board in <span class="sb-pill run">Working</span>. When Claude asks its question, the chat
moves to <span class="sb-pill need">Needs you</span>. Select the button on its card to answer. Your answer goes
to the chat on the other computer, and the chat moves back to **Working**.

See [Answer from the board](features/answer-from-the-board.md).

## Next steps

- [The board](board.md): what the columns and cards mean.
- [Chats and what they cost](chats.md): what a reply costs.
- [Terminals](terminals.md): open a chat's terminal.
- [Install Switchboard](install.md#away-from-home): reach the board away from home.
- [Troubleshooting](troubleshooting.md): fix a problem.
