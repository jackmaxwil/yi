#!/usr/bin/perl
# rustc_slot.pl <command...>: run one compiler while holding one of this machine's compiler slots, waiting while all are held.
# Incident: four checks each let cargo start a compiler per core, 64 on 16 cores; the machine sat at load 300 and every one crawled.
# A slot is a lock file the kernel frees when this process exits. No compiler waits for another, so a full set always drains.
use strict;
use warnings;
use Fcntl qw(:flock);

die "rustc_slot.pl <command...>\n" unless @ARGV;
my $dir = $ENV{RUSTC_SLOT_DIR} || "/tmp/yi-rustc-slots-$<";
my $count = $ENV{RUSTC_SLOTS} || do { my $n = $^O eq 'darwin' ? `/usr/sbin/sysctl -n hw.ncpu` : `nproc`; $n =~ /^(\d+)/ ? $1 : 8 };
mkdir $dir, 0700;
my $held;
SLOT: while (1) {
    my $open = 0;
    for my $n (1 .. $count) {
        # A sandboxed build may not write here; it compiles without a slot rather than not at all.
        open my $file, '>>', "$dir/$n" or next;
        $open++;
        if (flock $file, LOCK_EX | LOCK_NB) { $held = $file; last SLOT }
    }
    last unless $open;
    select undef, undef, undef, 0.05 + rand 0.05;
}
# The lock stays in this process alone (perl opens files close-on-exec): the sccache server a compile starts would otherwise hold it for good.
my $child = fork;
defined $child or exec { $ARGV[0] } @ARGV;
if (!$child) { exec { $ARGV[0] } @ARGV or do { print STDERR "rustc_slot.pl: $ARGV[0]: $!\n"; require POSIX; POSIX::_exit(127) } }
$SIG{$_} = sub { kill 'TERM', $child } for qw(TERM INT HUP);
1 while waitpid($child, 0) == -1 && $!{EINTR};
exit($? & 127 ? 128 + ($? & 127) : $? >> 8);
