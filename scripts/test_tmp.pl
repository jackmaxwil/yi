#!/usr/bin/perl
# Incident: a suite run left ~96,000 entries (20 GiB) in the user TMPDIR by 2026-11-03: tests that
# build dirs under temp_dir() by hand, and runs nextest killed before any Drop ran.
# Every test process gets its own TMPDIR and this wrapper removes it, however the test ends.
# Perl, not bash: bash, mktemp and rm were 42 ms of CPU a test over 7,711 tests, an eighth of the suite.
use strict;
use warnings;

die "test_tmp.pl <command...>\n" unless @ARGV;
my $root = $ENV{TMPDIR} || '/tmp';
my @letters = ('A' .. 'Z', 'a' .. 'z', 0 .. 9);
my $tmp;
for (1 .. 100) {
    my $try = "$root/yt." . join '', map { $letters[rand @letters] } 1 .. 6;
    if (mkdir $try, 0700) { $tmp = $try; last }
    $!{EEXIST} or die "test_tmp.pl: $try: $!\n";
}
defined $tmp or die "test_tmp.pl: no free name under $root\n";

my $child;
my $stopped = 0;
$SIG{$_} = sub { $stopped = 1; kill 'TERM', $child if $child } for qw(TERM INT HUP);
$child = fork;
if (!defined $child) { rmdir $tmp; die "test_tmp.pl: fork: $!\n" }
if (!$child) {
    $SIG{$_} = 'DEFAULT' for qw(TERM INT HUP);
    $ENV{TMPDIR} = $tmp;
    exec { $ARGV[0] } @ARGV or do { print STDERR "test_tmp.pl: $ARGV[0]: $!\n"; require POSIX; POSIX::_exit(127) };
}
# A signal that came before the fork found no child to pass it to.
kill 'TERM', $child if $stopped;
1 while waitpid($child, 0) == -1 && $!{EINTR};
my $status = $?;
# rmdir alone settles a test that left nothing, which is most of them; rm runs only for the rest.
rmdir $tmp or system 'rm', '-rf', $tmp;
exit 143 if $stopped;
exit($status & 127 ? 128 + ($status & 127) : $status >> 8);
