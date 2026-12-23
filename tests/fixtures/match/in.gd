extends Node

enum Kind { A, B }


func simple(k: Kind, n: int):
	match k:
		Kind.A:
			return 1
		Kind.B:
			pass
	match n:
		1, 2:
			return 2
		_:
			return 3


func complex(v):
	for i in 3:
		match v:
			[1, var x, ..]:
				print(x)
			{"name": var n, "kind": "a"}:
				print(n)
			var y when y is int and y > 2:
				break
			_:
				continue
