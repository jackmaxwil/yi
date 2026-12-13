# The second machine `just second-machine` measures a remote daemon against: OpenSSH and git on
# Alpine, one login user, no yi. The run mounts a static Linux yi and passes its public key.
# Incident: Alpine ships AllowTcpForwarding no, which also refuses a forward of a Unix socket.
FROM alpine:3.21
RUN apk add --no-cache openssh-server git \
 && ssh-keygen -A \
 && adduser -D yi \
 && echo 'yi:*' | chpasswd -e \
 && sed -i 's/^AllowTcpForwarding no/AllowTcpForwarding yes/' /etc/ssh/sshd_config \
 && printf 'PasswordAuthentication no\nStrictModes no\nAllowStreamLocalForwarding yes\n' \
      >> /etc/ssh/sshd_config
# Incident: every connection arrives from Docker's one gateway address, so sshd's per-source
# penalty for one early failed login refused every retry of the run.
RUN echo 'PerSourcePenalties no' >> /etc/ssh/sshd_config
EXPOSE 22
CMD ["sh", "-c", "mkdir -p /home/yi/.ssh && echo \"$AUTHORIZED_KEY\" > /home/yi/.ssh/authorized_keys && exec /usr/sbin/sshd -D -e"]
