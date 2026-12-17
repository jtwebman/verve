#!/usr/bin/perl -p
# Trusted syntax-only transform from cvc5's Alethe printer to SMT-LIB terms Carcara parses.
# Rationals n/d become (/ n.0 d.0) (Real), negative ints -n become (- n). Values never change.
s{(?<![\w@.\/-])(-?)(\d+)/(\d+)(?![\w.\/])}{($1 ? "(- (/ $2.0 $3.0))" : "(/ $2.0 $3.0)")}ge;
s{(?<![\w@.\/-])-(\d+)}{(- $1)}g;
