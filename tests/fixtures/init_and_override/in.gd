extends Node


class Base:
	var id: int

	func _init(value: int):
		id = value

	func describe(prefix: String) -> String:
		return prefix + str(id)


class Derived extends Base:
	func _init():
		super(5)

	func describe(prefix: String) -> String:
		return "derived " + super(prefix)
