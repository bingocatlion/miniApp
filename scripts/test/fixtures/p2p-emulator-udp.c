#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static void die(const char *operation) {
    perror(operation);
    exit(EXIT_FAILURE);
}

/* An isolated emulator remaps just one UDP endpoint for this test process. */
int main(int argc, char *argv[]) {
    if (argc != 3) return EXIT_FAILURE;
    int to_android = strcmp(argv[1], "android") == 0;
    if (!to_android && strcmp(argv[1], "ios") != 0) return EXIT_FAILURE;
    char *end = NULL;
    long port = strtol(argv[2], &end, 10);
    if (*end || port < 1 || port > 65535) return EXIT_FAILURE;

    int ingress = socket(AF_INET, SOCK_DGRAM, 0);
    int target = socket(AF_INET, SOCK_DGRAM, 0);
    if (ingress < 0 || target < 0) die("socket");

    struct sockaddr_in guest = { .sin_family = AF_INET };
    guest.sin_port = htons(to_android ? 0 : (unsigned short)port);
    inet_pton(AF_INET, to_android ? "10.0.2.15" : "127.0.0.1", &guest.sin_addr);
    socklen_t length = sizeof(guest);
    if (bind(ingress, (struct sockaddr *)&guest, length) ||
        getsockname(ingress, (struct sockaddr *)&guest, &length)) die("bind guest");

    struct sockaddr_in loopback = {
        .sin_family = AF_INET,
        .sin_port = htons((unsigned short)port)
    };
    inet_pton(AF_INET, to_android ? "127.0.0.1" : "10.0.2.2", &loopback.sin_addr);
    if (connect(target, (struct sockaddr *)&loopback, sizeof(loopback))) die("connect fixture endpoint");

    printf("%ld %u\n", (long)getpid(), ntohs(guest.sin_port));
    fflush(stdout);

    /* The console redirection belongs to one QUIC peer. */
    unsigned char packet[65536];
    struct sockaddr_in source;
    length = sizeof(source);
    ssize_t size = recvfrom(ingress, packet, sizeof(packet), 0, (struct sockaddr *)&source, &length);
    if (size < 0) die("receive first packet");
    if (connect(ingress, (struct sockaddr *)&source, length)) die("connect peer");
    if (send(target, packet, (size_t)size, 0) != size) die("forward first packet");

    struct pollfd sockets[] = {{ingress, POLLIN, 0}, {target, POLLIN, 0}};
    while (1) {
        if (poll(sockets, 2, -1) < 0) {
            if (errno == EINTR) continue;
            die("poll");
        }
        for (int i = 0; i < 2; ++i) {
            if (sockets[i].revents & (POLLERR | POLLHUP | POLLNVAL)) return EXIT_FAILURE;
            if (!(sockets[i].revents & POLLIN)) continue;
            size = recv(sockets[i].fd, packet, sizeof(packet), 0);
            if (size < 0) die("receive");
            if (send(sockets[1 - i].fd, packet, (size_t)size, 0) != size) die("forward");
        }
    }
}
