#!/usr/bin/perl
# Incident: a suite run left ~96,000 entries (20 GiB) in the user TMPDIR by 2026-11-03: tests that
# build dirs under temp_dir() by hand, and runs nextest killed before any Drop ran.
# Every test process gets its own TMPDIR and this wrapper removes it, however the test ends.
# Perl, not bash: bash, mktemp and rm were 42 ms of CPU a test over 7,711 tests, an eighth of the suite.
use strict;
use warnings;

die "test_tmp.pl <command...>\n" unless @ARGV;
my $root = $ENV{TMPDIR} || '/tmp';
# Incident: macOS's own TMPDIR ends in a slash, and a box refuses the `T//yt.` path that made.
$root =~ s{(?<=.)/+$}{};
# A run that was killed cleaned nothing up. Its lock died with it, so a later run can tell: a shared
# flock on the folder (1), asked for here without waiting (2|4), and an hour for the gap before it.
if (opendir my $all, $root) {
    for my $left (map { "$root/$_" } grep { /^yt\./ } readdir $all) {
        next unless !-l $left && -d _ && -M _ > 1 / 24;
        sysopen my $lock, $left, 0 or next;
        flock $lock, 2 | 4 or next;
        system 'rm', '-rf', $left;
    }
}
my @letters = ('A' .. 'Z', 'a' .. 'z', 0 .. 9);
my $tmp;
for (1 .. 100) {
    my $try = "$root/yt." . join '', map { $letters[rand @letters] } 1 .. 6;
    if (mkdir $try, 0700) { $tmp = $try; last }
    $!{EEXIST} or die "test_tmp.pl: $try: $!\n";
}
defined $tmp or die "test_tmp.pl: no free name under $root\n";
my $held;
sysopen $held, $tmp, 0 and flock $held, 1;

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
