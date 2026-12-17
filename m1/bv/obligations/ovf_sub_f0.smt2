; expect: unsat
(set-logic QF_BV)
(declare-fun b () (_ BitVec 64))
(declare-fun a () (_ BitVec 64))
(assert (and (bvsgt a #b0000000000000000000000000000000000000000000000000000000000000000) (bvsge b #b0000000000000000000000000000000000000000000000000000000000000000)))
(assert (bvsge b (bvadd a #b0000000000000000000000000000000000000000000000000000000000000000)))
(assert (not (= (bvsub ((_ sign_extend 1) b) ((_ sign_extend 1) a)) ((_ sign_extend 1) (bvsub b a)))))
(check-sat)
